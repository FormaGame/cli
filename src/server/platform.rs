use super::*;
use std::io::{Read, Write};
pub(super) trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}
#[cfg(unix)]
pub fn private(path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let m = path.symlink_metadata()?;
    ensure!(
        m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o077 == 0,
        "use owner-only permissions (chmod 700 for directories, 600 for files)"
    );
    Ok(())
}
#[cfg(unix)]
pub fn connect(root: &Path, name: &str, pid: u32) -> Result<Box<dyn Stream>> {
    use std::os::{
        fd::AsRawFd,
        unix::{fs::FileTypeExt, net::UnixStream},
    };
    let path = root.join(name);
    private(&path)?;
    ensure!(
        path.symlink_metadata()?.file_type().is_socket(),
        "expected local control socket"
    );
    let cwd = std::env::current_dir()?;
    let socket = UnixStream::connect(path.strip_prefix(cwd).unwrap_or(&path))
        .context("cannot connect to local server. Verify runtime path length and server state")?;
    let fd = socket.as_raw_fd();
    // Fetch kernel credentials from this connected socket before writing.
    #[cfg(target_os = "linux")]
    unsafe {
        let mut c: libc::ucred = std::mem::zeroed();
        let mut n = size_of_val(&c) as libc::socklen_t;
        ensure!(
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut c).cast(),
                &mut n
            ) == 0
                && n as usize == size_of_val(&c)
                && c.uid == libc::geteuid()
                && c.pid as u32 == pid,
            "wrong control peer"
        );
    }
    #[cfg(target_os = "macos")]
    unsafe {
        let (mut uid, mut gid, mut peer) = (0, 0, 0i32);
        let mut n = size_of_val(&peer) as libc::socklen_t;
        ensure!(
            libc::getpeereid(fd, &mut uid, &mut gid) == 0
                && uid == libc::geteuid()
                && libc::getsockopt(
                    fd,
                    libc::SOL_LOCAL,
                    libc::LOCAL_PEERPID,
                    (&raw mut peer).cast(),
                    &mut n
                ) == 0
                && n == 4
                && peer as u32 == pid,
            "wrong control peer"
        );
    }
    socket.set_read_timeout(Some(Duration::from_secs(30)))?;
    socket.set_write_timeout(Some(Duration::from_secs(30)))?;
    Ok(Box::new(socket))
}
#[cfg(windows)]
pub use win::{connect, create_private, private};
#[cfg(windows)]
mod win {
    use super::*;
    use crate::developer::session::windows::{operator_sid, verify_operator};
    use std::{
        os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle},
        ptr::null_mut,
    };
    use windows_sys::Win32::{
        Foundation::*,
        Security::{Authorization::*, *},
        Storage::FileSystem::*,
        System::Pipes::*,
    };
    struct Local(*mut std::ffi::c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }
    pub fn create_private(path: &Path) -> Result<()> {
        let s = format!("D:P(A;OICI;FA;;;{})", operator_sid()?);
        let mut desc = null_mut();
        // Windows allocates one self-relative descriptor owned by LocalFree.
        unsafe {
            ensure!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide(Path::new(&s)).as_ptr(),
                    SDDL_REVISION_1,
                    &mut desc,
                    null_mut()
                ) != 0,
                "cannot construct owner ACL"
            );
            let _desc = Local(desc);
            let attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: desc,
                bInheritHandle: 0,
            };
            if CreateDirectoryW(wide(path).as_ptr(), &attrs) == 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(err.into());
                }
            }
        }
        Ok(())
    }
    pub fn private(path: &Path) -> Result<()> {
        let f = File::options()
            .access_mode(READ_CONTROL)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        verify_acl(&f)
    }
    fn verify_acl(file: &File) -> Result<()> {
        let mut sid = null_mut();
        let mut desc = null_mut();
        let mut acl = null_mut();
        let mut owner = null_mut();
        let user = operator_sid()?;
        // The descriptor owns its owner SID, DACL and ACE storage until LocalFree.
        unsafe {
            ensure!(
                ConvertStringSidToSidW(wide(Path::new(&user)).as_ptr(), &mut sid) != 0,
                "cannot resolve operator SID"
            );
            let _sid = Local(sid);
            ensure!(
                GetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                    &mut owner,
                    null_mut(),
                    &mut acl,
                    null_mut(),
                    &mut desc
                ) == 0,
                "cannot inspect operator ACL"
            );
            let _desc = Local(desc);
            ensure!(
                !owner.is_null()
                    && EqualSid(owner, sid) != 0
                    && !acl.is_null()
                    && (*acl).AceCount > 0,
                "expected private operator ACL"
            );
            for i in 0..(*acl).AceCount {
                let mut ace = null_mut();
                ensure!(GetAce(acl, i.into(), &mut ace) != 0, "invalid operator ACL");
                let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
                ensure!(
                    (*allowed).Header.AceType == 0
                        && EqualSid((&raw mut (*allowed).SidStart).cast(), sid) != 0,
                    "restrict access to the operator SID"
                );
            }
        }
        Ok(())
    }
    pub fn connect(_: &Path, name: &str, pid: u32) -> Result<Box<dyn Stream>> {
        let pipe = File::options()
            .access_mode(READ_CONTROL | 0x00100183)
            .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
            .open(format!(r"\\.\pipe\forma-{name}"))?;
        let mut peer = 0;
        ensure!(
            unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut peer) } != 0
                && peer == pid,
            "wrong pipe process"
        );
        verify_operator(pid)?;
        verify_acl(&pipe)?;
        Ok(Box::new(pipe))
    }
}
pub fn birth(pid: u32, exe: &Path) -> Result<Option<u64>> {
    use sysinfo::*;
    let mut system = System::new();
    let id = Pid::from_u32(pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let Some(p) = system.process(id) else {
        return Ok(None);
    };
    if p.status() == ProcessStatus::Zombie {
        return Ok(None);
    }
    ensure!(
        p.exe()
            .context("cannot establish process image")?
            .canonicalize()?
            == exe.canonicalize()?,
        "process image mismatch. Refusing to control this PID"
    );
    ensure!(p.start_time() != 0, "unavailable process creation time");
    Ok(Some(p.start_time()))
}
