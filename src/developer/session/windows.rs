//! Win64 launcher. Possession of the sole inherited endpoint authenticates
//! the directly created child. The client PID of the pipe is the launcher.
use super::{Peer, random};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io,
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::{Pipes::*, Threading::*},
};

fn check(ok: i32) -> Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}
fn own(h: HANDLE) -> Result<OwnedHandle> {
    if h.is_null() || h == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error().into());
    }
    // All callers transfer ownership of a fresh CloseHandle-compatible handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
struct Local(*mut std::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
fn token_data(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> Result<Vec<usize>> {
    let mut len = 0;
    // Windows supplies the required size, including embedded SID storage.
    unsafe {
        GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut len);
        ensure!((4..=65536).contains(&len), "invalid Windows token data");
        let mut data = vec![0usize; (len as usize).div_ceil(size_of::<usize>())];
        check(GetTokenInformation(
            token.as_raw_handle(),
            class,
            data.as_mut_ptr().cast(),
            len,
            &mut len,
        ))?;
        Ok(data)
    }
}
#[derive(PartialEq)]
struct Identity {
    user: String,
    logon: String,
    session: u32,
    integrity: String,
}
fn identity(process: HANDLE) -> Result<Identity> {
    // Keep token buffers alive while reading their pointer-bearing structures.
    unsafe {
        let mut h = null_mut();
        check(OpenProcessToken(process, TOKEN_QUERY, &mut h)).context("OpenProcessToken failed")?;
        let token = own(h)?;
        let sid = |class| -> Result<String> {
            let data = token_data(&token, class)
                .with_context(|| format!("GetTokenInformation({class}) failed"))?;
            let p = data.as_ptr();
            let id = if class == TokenLogonSid {
                let groups = &*p.cast::<TOKEN_GROUPS>();
                ensure!(groups.GroupCount == 1, "ambiguous logon SID");
                groups.Groups[0].Sid
            } else {
                (*p.cast::<SID_AND_ATTRIBUTES>()).Sid
            };
            let mut raw = null_mut();
            check(ConvertSidToStringSidW(id, &mut raw)).context("ConvertSidToStringSidW failed")?;
            let _guard = Local(raw.cast());
            let mut n = 0;
            while *raw.add(n) != 0 {
                n += 1;
            }
            Ok(String::from_utf16(std::slice::from_raw_parts(raw, n))?)
        };
        let elevated = token_data(&token, TokenElevation)?;
        ensure!(elevated[0] == 0, "run forma dev without elevation");
        Ok(Identity {
            user: sid(TokenUser)?,
            logon: sid(TokenLogonSid)?,
            session: token_data(&token, TokenSessionId)?[0] as u32,
            integrity: sid(TokenIntegrityLevel)?,
        })
    }
}
pub(super) struct Process(OwnedHandle);
impl Process {
    pub fn exit_code(&self, wait_ms: u32) -> Result<Option<u32>> {
        let handle = self.0.as_raw_handle();
        match unsafe { WaitForSingleObject(handle, wait_ms) } {
            WAIT_TIMEOUT => Ok(None),
            WAIT_OBJECT_0 => {
                let mut code = 0;
                check(unsafe { GetExitCodeProcess(handle, &mut code) })?;
                Ok(Some(code))
            }
            _ => Err(io::Error::last_os_error().into()),
        }
    }
}
fn pipe(id: &Identity) -> Result<(File, OwnedHandle)> {
    let name = wide(&format!(r"\\.\pipe\forma-{}", random()?));
    // Individual byte read/write and attribute rights. No FILE_CREATE_PIPE_INSTANCE.
    let rights = 0x00100183;
    let acl = wide(&format!("D:P(A;;0x{rights:08x};;;{})", id.logon));
    unsafe {
        let mut desc = null_mut();
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl.as_ptr(),
            SDDL_REVISION_1,
            &mut desc,
            null_mut(),
        ))
        .context("ConvertStringSecurityDescriptorToSecurityDescriptorW failed")?;
        let _desc = Local(desc);
        let attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: desc,
            bInheritHandle: 0,
        };
        let server = own(CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            65536,
            65536,
            0,
            &attrs,
        ))
        .context("CreateNamedPipeW failed")?;
        let client = own(CreateFileW(
            name.as_ptr(),
            rights,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        ))
        .context("CreateFileW on private named pipe failed")?;
        let mut pid = 0;
        check(GetNamedPipeServerProcessId(
            client.as_raw_handle(),
            &mut pid,
        ))
        .context("GetNamedPipeServerProcessId failed")?;
        ensure!(pid == GetCurrentProcessId(), "unexpected pipe owner");
        check(GetNamedPipeClientProcessId(
            server.as_raw_handle(),
            &mut pid,
        ))
        .context("GetNamedPipeClientProcessId failed")?;
        ensure!(pid == GetCurrentProcessId(), "unexpected pipe connector");
        Ok((File::from(server), client))
    }
}
struct Attributes(LPPROC_THREAD_ATTRIBUTE_LIST);
impl Drop for Attributes {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.0) }
    }
}
// Synchronous duplicate handles share a file object. Never block a write
// behind an outstanding read while the peer is waiting for hello.
struct Reader(File);
impl io::Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let mut available = 0;
            if unsafe {
                PeekNamedPipe(
                    self.0.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut(),
                )
            } == 0
            {
                return Err(io::Error::last_os_error());
            }
            if available > 0 {
                let n = buf.len().min(available as usize);
                return self.0.read(&mut buf[..n]);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}
pub fn launch(exe: &std::path::Path, version: u8, extra: bool) -> Result<Peer> {
    let parent = identity(unsafe { GetCurrentProcess() })?;
    let (server, child) = pipe(&parent)?;
    let root = std::env::current_dir()?;
    let root = root.to_str().context("Unicode experience path required")?;
    let exe = exe.to_str().context("Unicode client path required")?;
    ensure!(
        !exe.contains('"') && !root.contains('"') && !root.ends_with('\\'),
        "invalid launch path"
    );
    let mut command = wide(&format!("\"{exe}\" \"-FormaExperience={root}\" -FormaDev"));
    let application = wide(exe);
    // Keep the handle array and attribute storage alive until CreateProcessW
    // returns. Only stdin is in the allowlist, with no shell or launcher.
    unsafe {
        let mut size = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        ensure!(size > 0, "no attribute storage");
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        check(InitializeProcThreadAttributeList(list, 1, 0, &mut size))?;
        let _list = Attributes(list);
        let handle = child.as_raw_handle();
        check(SetHandleInformation(
            handle,
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        ))?;
        check(UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            (&handle as *const HANDLE).cast(),
            size_of::<HANDLE>(),
            null_mut(),
            null(),
        ))?;
        let mut start = STARTUPINFOEXW::default();
        start.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        start.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        start.StartupInfo.hStdInput = handle;
        start.lpAttributeList = list;
        let mut info = PROCESS_INFORMATION::default();
        check(CreateProcessW(
            application.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED,
            null(),
            null(),
            &start.StartupInfo,
            &mut info,
        ))
        .context("CreateProcessW failed")?;
        drop(child);
        let process = own(info.hProcess)?;
        let thread = own(info.hThread)?;
        // Abort only a never-started suspended child if its token differs.
        let child_id = identity(process.as_raw_handle());
        if child_id.as_ref().ok() != Some(&parent) {
            TerminateProcess(process.as_raw_handle(), 1);
            match child_id {
                Err(e) => {
                    return Err(e.context("cannot read developer child process token"));
                }
                Ok(_) => anyhow::bail!("developer child process token differs from parent"),
            }
        }
        if ResumeThread(thread.as_raw_handle()) == u32::MAX {
            TerminateProcess(process.as_raw_handle(), 1);
            anyhow::bail!("ResumeThread failed for developer process");
        }
        let mut peer = Peer::connect(Reader(server.try_clone()?), server, version, extra)?;
        peer.process = Some(Process(process));
        Ok(peer)
    }
}

pub(crate) fn operator_sid() -> Result<String> {
    Ok(identity(unsafe { GetCurrentProcess() })?.user)
}
pub(crate) fn verify_operator(pid: u32) -> Result<()> {
    // Open only a query handle. The pipe itself supplies the peer PID.
    unsafe {
        let peer = own(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid))?;
        ensure!(
            identity(peer.as_raw_handle())? == identity(GetCurrentProcess())?,
            "wrong local operator or logon"
        );
    }
    Ok(())
}
