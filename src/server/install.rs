use super::*;
use crate::cache::digest;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Seek, SeekFrom},
};

pub struct Source {
    pub directory: PathBuf,
    pub key: String,
    pub digest: String,
}
#[derive(Debug, serde::Serialize)]
pub struct Installation {
    pub digest: String,
    pub build: String,
    pub executable: PathBuf,
}

pub(super) struct Metadata {
    raw: Vec<u8>,
    sig: Vec<u8>,
    pub(super) doc: Value,
}
impl Source {
    pub(super) fn verified(&self) -> Result<Metadata> {
        ensure!(
            store::safe(&self.directory)?,
            "missing engineering directory"
        );
        let raw=data(&self.directory.join("artifact.json"),4<<20)
        .context("supply 09D artifact.json, artifact.sig and server.zip. Legacy 08C builds require repackaging")?;
        ensure!(
            digest(&raw) == self.digest,
            "artifact.json differs from approved manifest SHA-256"
        );
        let sig = data(&self.directory.join("artifact.sig"), 1024)
            .context("restore detached artifact.sig")?;
        let proof = object(&sig)?;
        let key = STANDARD.decode(&self.key)?;
        let id = digest(&key);
        ensure!(
            key.len() == 32 && id != sdk::manifest::FIXTURE && self.key != sdk::manifest::PUBLIC,
            "use an independent approved server key. SDK and fixture keys are forbidden"
        );
        ensure!(
            proof.as_object().unwrap().len() == 4
                && proof["algorithm"] == "Ed25519"
                && proof["schema"] == 1
                && proof["key_id"] == id,
            "invalid server signature metadata"
        );
        let signature =
            STANDARD.decode(proof["signature"].as_str().context("missing signature")?)?;
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
            .verify(&raw, &signature)
            .map_err(|_| anyhow::anyhow!("invalid signature. Verify the installer trust root"))?;
        let doc = object(&raw)?;
        schema::check(&schema::ARTIFACT, &doc, "artifact.json")?;
        compatible(&doc)?;
        Ok(Metadata { raw, sig, doc })
    }
}
fn compatible(d: &Value) -> Result<()> {
    ensure!(
        d["fingerprint"] == FINGERPRINT,
        "incompatible SDK. Rebuild server against 09D {FINGERPRINT}"
    );
    provenance(d)?;
    let target = match std::env::consts::OS {
        "macos" => "Mac",
        "linux" => "Linux",
        "windows" => "Win64",
        _ => bail!("unsupported host"),
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        std::env::consts::ARCH
    };
    #[cfg(windows)]
    let os = platform::windows_family()?;
    #[cfg(not(windows))]
    let os = sysinfo::System::long_os_version().context("cannot identify OS")?;
    let req = &d["requirements"];
    ensure!(
        d["platform"] == target && d["architecture"] == arch && req["os"] == os,
        "obtain an approved server for {target} {arch} ({os})"
    );
    ensure!(
        req["dependencies"] == json!([]),
        "unverified system dependencies. Request a self-contained server"
    );
    let mut names = HashMap::new();
    let mut total = 0;
    for file in rows(d) {
        let path = file["path"].as_str().unwrap();
        total += file["bytes"].as_u64().unwrap();
        for (i, _) in path
            .match_indices('/')
            .chain(std::iter::once((path.len(), "")))
        {
            let prefix = &path[..i];
            ensure!(
                !prefix.ends_with('.') && !crate::reserved_file(prefix.rsplit('/').next().unwrap()),
                "unsafe artifact path"
            );
            let entry = (prefix, i == path.len());
            if let Some(prev) = names.insert(prefix.to_ascii_lowercase(), entry) {
                ensure!(
                    prev == entry && !entry.1,
                    "duplicate or conflicting artifact paths"
                );
            }
        }
    }
    ensure!(
        total <= req["freeBytes"].as_u64().unwrap(),
        "manifest understates staging space"
    );
    ensure!(
        rows(d).iter().any(|r| r["path"] == d["entrypoint"]),
        "missing server executable"
    );
    Ok(())
}
fn rows(d: &Value) -> &[Value] {
    d["requiredFiles"].as_array().unwrap()
}
pub(super) fn native(path: &Path) -> Result<()> {
    let mut f = File::open(path)?;
    let mut header = [0u8; 64];
    f.read_exact(&mut header)
        .context("missing native executable header")?;
    let arm = cfg!(target_arch = "aarch64");
    let ok = if cfg!(windows) {
        f.seek(SeekFrom::Start(
            u32::from_le_bytes(header[60..].try_into().unwrap()) as u64,
        ))?;
        let mut pe = [0; 24];
        f.read_exact(&mut pe)?;
        header.starts_with(b"MZ")
            && pe.starts_with(b"PE\0\0")
            && pe[4..6] == if arm { [0x64, 0xaa] } else { [0x64, 0x86] }
            && pe[22] & 2 != 0
            && pe[23] & 32 == 0
    } else if cfg!(target_os = "macos") {
        header.starts_with(&[0xcf, 0xfa, 0xed, 0xfe, if arm { 12 } else { 7 }, 0, 0, 1])
            && header[12..16] == 2u32.to_le_bytes()
    } else {
        header.starts_with(b"\x7fELF\x02\x01\x01")
            && matches!(header[16], 2 | 3)
            && header[17..20] == [0, if arm { 183 } else { 62 }, 0]
    };
    ensure!(ok, "wrong native executable type or architecture");
    Ok(())
}
// zip 2 indexes entries by name. Independently walk central records to detect
// overwritten duplicates, and compare local headers before creating any files.
fn extract(path: &Path, d: &Value, dest: &Path) -> Result<()> {
    regular(path)?;
    let mut f = File::open(path)?;
    ensure!(
        f.metadata()?.len() == d["bytes"] && hash_stream(&mut f)? == d["sha256"],
        "server.zip checksum or length mismatch"
    );
    f.rewind()?;
    let mut archive = zip::ZipArchive::new(f.try_clone()?)?;
    ensure!(
        archive.offset() == 0 && archive.len() == rows(d).len(),
        "unexpected ZIP file set"
    );
    let mut offset = archive.central_directory_start();
    let mut spans = vec![];
    let mut expected: HashMap<_, _> = rows(d)
        .iter()
        .map(|r| (r["path"].as_str().unwrap(), r))
        .collect();
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        let name = file.name();
        let row = expected.remove(name).context("unapproved ZIP path")?;
        let mode = file.unix_mode().unwrap_or_default();
        ensure!(
            file.central_header_start() == offset
                && file.name_raw() == name.as_bytes()
                && matches!(mode & 0o170000, 0 | 0o100000)
                && file.is_file()
                && !file.encrypted()
                && matches!(
                    file.compression(),
                    zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
                )
                && file.size() == row["bytes"],
            "unsafe ZIP entry"
        );
        f.seek(SeekFrom::Start(offset))?;
        let mut h = [0; 46];
        f.read_exact(&mut h)?;
        offset += 46
            + [28, 30, 32]
                .iter()
                .map(|&i| u16::from_le_bytes([h[i], h[i + 1]]) as u64)
                .sum::<u64>();
        f.seek(SeekFrom::Start(file.header_start()))?;
        let mut local = [0; 30];
        f.read_exact(&mut local)?;
        let mut raw = vec![0; name.len()];
        f.read_exact(&mut raw)?;
        ensure!(
            local.starts_with(b"PK\x03\x04")
                && local[6..10] == h[8..12]
                && local[26..28] == (name.len() as u16).to_le_bytes()
                && raw == name.as_bytes(),
            "conflicting local ZIP header"
        );
        spans.push((
            file.header_start(),
            file.data_start()
                .checked_add(file.compressed_size())
                .context("invalid ZIP span")?,
        ));
    }
    spans.sort();
    ensure!(
        spans.windows(2).all(|p| p[0].1 <= p[1].0)
            && spans.last().unwrap().1 <= archive.central_directory_start(),
        "overlapping ZIP entries"
    );
    f.seek(SeekFrom::Start(offset))?;
    let mut end = [0; 4];
    f.read_exact(&mut end)?;
    ensure!(
        &end == b"PK\x05\x06" || &end == b"PK\x06\x06",
        "extra ZIP records"
    );
    // Keep the verified file handle even if the source directory is replaced.
    drop(archive);
    f.rewind()?;
    let mut archive = zip::ZipArchive::new(f)?;
    for row in rows(d) {
        let name = row["path"].as_str().unwrap();
        let path = dest.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        let mut out = File::create_new(&path)?;
        let size = row["bytes"].as_u64().unwrap();
        ensure!(
            std::io::copy(&mut archive.by_name(name)?.take(size + 1), &mut out)? == size,
            "wrong expanded length"
        );
        #[cfg(unix)]
        if d["entrypoint"] == name {
            use std::os::unix::fs::PermissionsExt;
            out.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        out.sync_all()?;
    }
    Ok(())
}
fn inspect(root: &Path, d: &Value, id: &str) -> Result<Installation> {
    let base = root.join("payload");
    ensure!(store::safe(&base)? && base.is_dir(), "missing payload");
    let mut files = HashSet::new();
    for entry in walkdir::WalkDir::new(&base).follow_links(false) {
        let entry = entry?;
        ensure!(store::safe(entry.path())?, "unsafe installed path");
        if !entry.file_type().is_dir() {
            ensure!(entry.file_type().is_file(), "unexpected file type");
            files.insert(entry.into_path());
        }
    }
    for row in rows(d) {
        let path = base.join(row["path"].as_str().unwrap());
        ensure!(
            files.remove(&path)
                && path.metadata()?.len() == row["bytes"]
                && hash_file(&path)? == row["sha256"],
            "missing or modified server file {}. Restore approved build",
            row["path"]
        );
    }
    ensure!(files.is_empty(), "unexpected files in server installation");
    let executable = base.join(d["entrypoint"].as_str().unwrap());
    if rows(d).iter().any(|r| r["path"] == "version.json") {
        let v = object(&data(&base.join("version.json"), 1 << 20)?)?;
        embedded(d, &v)?;
    }
    native(&executable)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            executable.metadata()?.permissions().mode() & 0o100 != 0,
            "restore server execute permission"
        );
    }
    Ok(Installation {
        digest: id.into(),
        build: d["buildId"].as_str().unwrap().into(),
        executable,
    })
}
// A reader pins one open file, never just a path or a PID.
pub(super) struct VerifiedImage {
    pub digest: String,
    file: File,
    #[cfg(unix)]
    stamp: ImageStamp,
}

#[cfg(unix)]
#[derive(PartialEq)]
struct ImageStamp {
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}
#[cfg(unix)]
impl ImageStamp {
    fn read(file: &File) -> Result<Self> {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata()?;
        ensure!(
            m.is_file() && m.nlink() == 1,
            "unlinked or multiply linked executable"
        );
        Ok(Self {
            device: m.dev(),
            inode: m.ino(),
            length: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        })
    }
}

impl Manager {
    pub(super) fn location(&self, id: &str) -> Result<PathBuf> {
        schema::check(
            &schema::ARTIFACT["properties"]["sha256"],
            &json!(id),
            "manifest pin",
        )?;
        Ok(self.root.join("installs").join(format!("{VERSION}-{id}")))
    }
    fn authenticated(&self, id: &str) -> Result<(PathBuf, Value)> {
        let directory = self.location(id)?;
        ensure!(
            store::safe(&directory)?,
            "missing installation. Run forma server install"
        );
        platform::private(&directory)?;
        let key = String::from_utf8(data(&directory.join("installer.pub"), 128)?)?;
        let src = Source {
            directory,
            key,
            digest: id.to_string(),
        };
        let doc = src.verified()?.doc;
        Ok((src.directory, doc))
    }
    pub(crate) fn installed(&self, id: &str) -> Result<Installation> {
        let (directory, doc) = self.authenticated(id)?;
        inspect(&directory, &doc, id)
    }
    // Live control rechecks the signed executable identity. Full content checks
    // run at install, validation and every launch, outside the drain deadline.
    fn signed_image(&self, id: &str) -> Result<(Installation, String)> {
        let (directory, doc) = self.authenticated(id)?;
        let mut executable = directory.join("payload");
        let entry = doc["entrypoint"].as_str().unwrap();
        for part in entry.split('/') {
            ensure!(
                store::safe(&executable)? && executable.is_dir(),
                "missing executable directory"
            );
            executable.push(part);
        }
        let row = rows(&doc)
            .iter()
            .find(|row| row["path"] == entry)
            .context("unlisted executable")?;
        Ok((
            Installation {
                digest: id.into(),
                build: doc["buildId"].as_str().unwrap().into(),
                executable,
            },
            row["sha256"].as_str().unwrap().to_owned(),
        ))
    }
    pub(super) fn running_image(&self, id: &str) -> Result<Installation> {
        let (i, expected) = self.signed_image(id)?;
        ensure!(
            hash_file(&i.executable)? == expected,
            "server executable changed. Refusing control"
        );
        Ok(i)
    }

    // Hash before queuing for control. Deny writes/deletes on Windows.
    // Unix must also detect in-place edits on the still-open inode.
    pub(super) fn prepare_image(&self, id: &str) -> Result<VerifiedImage> {
        let (i, expected) = self.signed_image(id)?;
        regular(&i.executable)?;
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ);
        }
        let mut file = options.open(&i.executable)?;
        #[cfg(unix)]
        let stamp = ImageStamp::read(&file)?;
        ensure!(
            hash_stream(&mut file)? == expected,
            "server executable changed. Refusing control"
        );
        #[cfg(unix)]
        ensure!(
            stamp == ImageStamp::read(&file)?,
            "executable changed during verification"
        );
        Ok(VerifiedImage {
            digest: id.into(),
            file,
            #[cfg(unix)]
            stamp,
        })
    }
    pub(super) fn recheck_image(&self, held: &VerifiedImage) -> Result<Installation> {
        let (i, expected) = self.signed_image(&held.digest)?;
        regular(&i.executable)?;
        let current = File::open(&i.executable)?;
        #[cfg(unix)]
        {
            ensure!(
                ImageStamp::read(&held.file)? == held.stamp
                    && ImageStamp::read(&current)? == held.stamp,
                "verified executable changed before control"
            );
            // Do not rely on whole-second timestamps on coarse filesystems.
            if held.stamp.changed.1 == 0 {
                ensure!(
                    hash_file(&i.executable)? == expected,
                    "server executable changed"
                );
            }
        }
        #[cfg(windows)]
        {
            let _ = expected;
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Storage::FileSystem::*;
            fn identity(f: &File) -> Result<(u32, u32, u32)> {
                unsafe {
                    let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
                    ensure!(
                        GetFileInformationByHandle(f.as_raw_handle(), &mut info) != 0
                            && info.nNumberOfLinks == 1
                            && (info.nFileIndexHigh != 0 || info.nFileIndexLow != 0),
                        "cannot establish executable identity"
                    );
                    Ok((
                        info.dwVolumeSerialNumber,
                        info.nFileIndexHigh,
                        info.nFileIndexLow,
                    ))
                }
            }
            ensure!(
                identity(&held.file)? == identity(&current)?,
                "verified executable replaced before control"
            );
        }
        Ok(i)
    }
    pub fn active(&self) -> Result<Option<Installation>> {
        let path = self.root.join("active");
        if !store::safe(&path)? {
            return Ok(None);
        }
        self.installed(std::str::from_utf8(&data(&path, 64)?)?)
            .map(Some)
    }
    pub fn install(&self, source: Option<&Source>, check: bool) -> Result<Installation> {
        let Some(src) = source else {
            return self.active()?.context("no approved public 09D server available. Use --artifact DIR --public-key BASE64 --manifest-sha256 SHA from an independent engineering handoff");
        };
        let _lock = guard(&self.root.join("install.guard"))?;
        ensure!(
            store::safe(&src.directory)? && src.directory.is_dir(),
            "supply a private engineering build directory"
        );
        platform::private(&src.directory)
            .context("restrict the engineering bundle to the operator")?;
        let mut names = fs::read_dir(&src.directory)?
            .map(|r| r.map(|e| e.file_name()))
            .collect::<std::io::Result<Vec<_>>>()?;
        names.sort();
        ensure!(
            names == ["artifact.json", "artifact.sig", "server.zip"],
            "expected only artifact.json, artifact.sig and server.zip. Unsigned Server-Shipping.* output needs a fresh signed build"
        );
        let m = src.verified()?;
        let build = m.doc["buildId"].as_str().unwrap();
        let index = self.root.join("builds");
        dir(&index)?;
        let pin = index.join(digest(build.as_bytes()));
        if store::safe(&pin)? {
            ensure!(
                data(&pin, 64)? == src.digest.as_bytes(),
                "buildId already pinned to a different manifest. Obtain a unique signed build ID"
            );
        }
        let final_path = self.location(&src.digest)?;
        let base = self.root.join("installs");
        dir(&base)?;
        ensure!(
            storage(&base)? >= m.doc["requirements"]["freeBytes"].as_u64().unwrap(),
            "free staging space before installing"
        );
        let tmp = tempfile::Builder::new()
            .prefix(".incoming-")
            .tempdir_in(&base)?;
        let stage = tmp.path().join("build");
        dir(&stage)?;
        let payload = stage.join("payload");
        dir(&payload)?;
        extract(&src.directory.join("server.zip"), &m.doc, &payload)
            .context("verify server.zip against approved metadata")?;
        for (name, bytes) in [
            ("artifact.json", m.raw.as_slice()),
            ("artifact.sig", &m.sig),
            ("installer.pub", src.key.as_bytes()),
        ] {
            store::atomic(&stage.join(name), bytes)?;
        }
        inspect(&stage, &m.doc, &src.digest)?;
        if check {
            return Ok(Installation {
                digest: src.digest.clone(),
                build: m.doc["buildId"].as_str().unwrap().into(),
                executable: final_path
                    .join("payload")
                    .join(m.doc["entrypoint"].as_str().unwrap()),
            });
        }
        if !store::safe(&final_path)? {
            fs::rename(stage, &final_path)?;
        }
        let installed = self.installed(&src.digest)?;
        store::atomic(&pin, src.digest.as_bytes())?;
        store::atomic(&self.root.join("active"), src.digest.as_bytes())?;
        Ok(installed)
    }
}

pub(super) fn provenance(d: &Value) -> Result<()> {
    let proof = &d["provenance"];
    ensure!(
        proof["channel"] == "engineering",
        "only independently approved engineering builds are supported. Production trust unavailable"
    );
    ensure!(
        d["revision"] != "0".repeat(40)
            && d["engine"]["revision"] != "0".repeat(40)
            && proof["patchSha256"] != "0".repeat(64)
            && proof["patchSha256"] != digest(&[]),
        "invalid source revision or patch identity"
    );
    if d["platform"] == "Win64" {
        ensure!(
            d["configuration"] == "Shipping"
                && d["entrypoint"] == "Forma/Binaries/Win64/FormaServer-Win64-Shipping-Cmd.exe",
            "require the signed direct Win64 Shipping Cmd server entrypoint"
        );
    }
    Ok(())
}
pub(super) fn embedded(d: &Value, v: &Value) -> Result<()> {
    for k in [
        "framework",
        "buildId",
        "revision",
        "platform",
        "architecture",
        "configuration",
    ] {
        ensure!(
            v[k] == d[k],
            "embedded version.json conflicts with signed {k}"
        );
    }
    let exe = rows(d)
        .iter()
        .find(|r| r["path"] == d["entrypoint"])
        .context("unlisted server program")?;
    ensure!(
        v["sdkFingerprint"] == d["fingerprint"]
            && v["engineRevision"] == d["engine"]["revision"]
            && v["engine"] == d["engine"]["version"]
            && v["engineChangelist"] == d["engine"]["changelist"]
            && v["program"] == d["entrypoint"]
            && v["programSha256"] == exe["sha256"]
            && v["uncommittedChanges"] == (d["provenance"]["state"] == "modified")
            && v.get("provenance").is_none_or(|x| x == &d["provenance"]),
        "embedded version.json identity conflicts with signed build"
    );
    Ok(())
}
