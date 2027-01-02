//! Dedicated-server supervision. CLI presentation is confined to the cli adapter.
pub mod cli;
mod control;
mod coordination;
pub mod deployment;
pub mod provisioning;
pub use coordination::Failure;
use coordination::{Budget, control_lock};
mod install;
mod platform;
mod profile;
mod runtime;
pub use runtime::LogReader;
mod schema;
use crate::developer::sdk::{
    self,
    manifest::{FINGERPRINT, VERSION, object},
    store,
};
use anyhow::{Context, Result, bail, ensure};
pub use control::{Action, Operation, Rejection};
pub use install::{Installation, Source};
pub use profile::{Profile, Validated};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn valid_host(s: &str) -> bool {
    s.len() <= 253
        && s.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}
fn dir(path: &Path) -> Result<()> {
    if !store::safe(path)? {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            if let Err(e) = fs::DirBuilder::new().mode(0o700).create(path)
                && e.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
        }
        #[cfg(windows)]
        platform::create_private(path)?;
    }
    ensure!(
        store::safe(path)? && path.is_dir(),
        "expected dedicated directory"
    );
    platform::private(path)
}
fn regular(path: &Path) -> Result<()> {
    ensure!(store::safe(path)?, "missing required file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            path.symlink_metadata()?.nlink() == 1,
            "refusing multiply linked file"
        );
    }
    ensure!(path.is_file(), "expected regular file");
    #[cfg(windows)]
    single_link(&File::open(path)?)?;
    Ok(())
}
#[cfg(windows)]
fn single_link(file: &File) -> Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    // By-handle metadata is needed because std does not expose Windows link counts.
    unsafe {
        let mut info = std::mem::zeroed();
        ensure!(
            GetFileInformationByHandle(file.as_raw_handle(), &mut info) != 0
                && info.nNumberOfLinks == 1,
            "require an unlinked regular file"
        );
    }
    Ok(())
}
fn data(path: &Path, limit: u64) -> Result<Vec<u8>> {
    regular(path)?;
    crate::signing::read(path, limit)
}
fn guard(path: &Path) -> Result<File> {
    if store::safe(path)? {
        regular(path)?;
    }
    let f = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    f.try_lock()
        .context("another server operation is active. Check forma server status or retry")?;
    Ok(f)
}
fn hash_file(path: &Path) -> Result<String> {
    regular(path)?;
    hash_stream(&mut File::open(path)?)
}
fn hash_stream(input: &mut File) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    std::io::copy(input, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
pub(crate) fn storage(path: &Path) -> Result<u64> {
    let path = path.canonicalize()?;
    let disks = sysinfo::Disks::new_with_refreshed_list();
    let d = disks
        .iter()
        .filter(|d| {
            let mount = d
                .mount_point()
                .canonicalize()
                .unwrap_or_else(|_| d.mount_point().into());
            path.starts_with(mount)
        })
        .max_by_key(|d| d.mount_point().components().count())
        .context("cannot verify available disk space")?;
    Ok(d.available_space())
}
#[derive(Clone)]
pub struct Manager {
    root: PathBuf,
}
impl Manager {
    pub fn open() -> Result<Self> {
        Self::at(sdk::location()?.join("servers"))
    }
    pub fn at(root: PathBuf) -> Result<Self> {
        ensure!(
            root.is_absolute(),
            "use an absolute operator data directory"
        );
        fs::create_dir_all(root.parent().context("invalid server directory")?)?;
        dir(&root)?;
        let root = root.canonicalize()?;
        for n in ["profiles", "installs"] {
            dir(&root.join(n))?;
        }
        Ok(Self { root })
    }
}
#[cfg(test)]
mod tests;
