//! Only retain one verified, fully rolled-back candidate per project.
//! A journal recovered after a crash never receives an ownership receipt.
use super::sdk::{self, store};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

pub(crate) fn fingerprint(root: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    for entry in WalkDir::new(root)
        .follow_root_links(false)
        .sort_by_file_name()
    {
        let entry = entry?;
        let path = entry.path();
        ensure!(store::safe(path)?, "unsafe recovery entry");
        let name = path
            .strip_prefix(root)?
            .to_str()
            .context("invalid recovery path")?;
        sha.update((name.len() as u64).to_le_bytes());
        sha.update(name);
        if entry.file_type().is_dir() {
            sha.update([0]);
            continue;
        }
        ensure!(entry.file_type().is_file(), "unexpected recovery object");
        sha.update([1]);
        let mut contents = Sha256::new();
        std::io::copy(&mut fs::File::open(path)?, &mut contents)?;
        sha.update(contents.finalize());
    }
    Ok(format!("{:x}", sha.finalize()))
}
fn receipt() -> Result<PathBuf> {
    let project = std::env::current_dir()?.canonicalize()?;
    let root = sdk::location()?;
    fs::create_dir_all(&root)?;
    ensure!(
        store::safe(&root)? && !root.canonicalize()?.starts_with(&project),
        "recovery receipts must be outside the project"
    );
    let dir = root.join("recovery");
    store::directory(&dir)?;
    Ok(dir.join(crate::cache::digest(project.as_os_str().as_encoded_bytes())))
}
fn verified(dir: &Path, hash: &str) -> bool {
    let check = || -> Result<bool> {
        ensure!(store::safe(dir)? && dir.is_dir(), "unsafe recovery");
        let mut items = fs::read_dir(dir)?;
        let first = items.next().context("empty recovery")??;
        Ok(first.file_name() == "rolled-back"
            && items.next().is_none()
            && fingerprint(&first.path())? == hash)
    };
    check().unwrap_or(false)
}
fn remove(dir: &Path, hash: &str) -> Result<()> {
    // Do not recursively delete additions discovered after verification.
    let entries = WalkDir::new(dir)
        .follow_root_links(false)
        .contents_first(true)
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(verified(dir, hash), "recovery changed during cleanup");
    for e in entries {
        ensure!(store::safe(e.path())?, "unsafe recovery path");
        if e.file_type().is_dir() {
            fs::remove_dir(e.path())?
        } else {
            fs::remove_file(e.path())?
        }
    }
    Ok(())
}
fn previous(path: &Path) -> Result<Option<(PathBuf, String)>> {
    if !store::safe(path)? {
        return Ok(None);
    }
    let text = String::from_utf8(crate::signing::read(path, 256)?)?;
    let (name, hash) = text.split_once(' ').context("invalid recovery receipt")?;
    ensure!(
        name.strip_prefix("recovered-")
            .is_some_and(|v| !v.is_empty() && v.bytes().all(|c| c.is_ascii_alphanumeric()))
            && hash.len() == 64
            && hash.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid recovery receipt"
    );
    Ok(Some((Path::new(".forma").join(name), hash.to_owned())))
}
pub(crate) fn retain(dir: &Path, hash: &str) -> Result<()> {
    ensure!(verified(dir, hash), "changed recovery preserved");
    let path = receipt()?;
    match previous(&path) {
        Ok(Some((old, sum))) if old != dir && verified(&old, &sum) => remove(&old, &sum)?,
        Err(e) => {
            remove(dir, hash)?;
            return Err(e);
        }
        _ => {}
    }
    let name = dir
        .file_name()
        .unwrap()
        .to_str()
        .context("invalid recovery name")?;
    store::atomic(&path, format!("{name} {hash}").as_bytes())
}
pub(crate) fn clean(dry: bool) -> Result<()> {
    crate::local::development::validate_manifest()?;
    let _dev = super::watch::guard()?;
    let _install = crate::transaction::lock()?;
    ensure!(
        !store::safe(Path::new(".forma/active"))?,
        "installation recovery pending. Run forma install first"
    );
    let path = receipt()?;
    let known = previous(&path)?;
    let mut count = 0;
    for item in fs::read_dir(".forma")? {
        let e = item?;
        if !e.file_name().to_string_lossy().starts_with("recovered-") {
            continue;
        }
        count += 1;
        let name = e.file_name().to_string_lossy().escape_default().to_string();
        if let Some((dir, hash)) = &known
            && *dir == e.path()
            && verified(dir, hash)
        {
            if dry {
                println!("Would remove verified rejected candidate {name}");
            } else {
                remove(dir, hash)?;
                fs::remove_file(&path)?;
                println!("Removed verified rejected candidate {name}");
            }
        } else {
            println!("Preserved {name} · unverified or modified");
        }
    }
    if count == 0 {
        println!("No recovery directories found.");
    }
    Ok(())
}

#[test]
fn modified_or_unsafe_recoveries_are_preserved() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("recovered-test");
    let body = dir.join("rolled-back");
    fs::create_dir_all(&body)?;
    fs::write(body.join("targets"), "forma.lock")?;
    let hash = fingerprint(&body)?;
    assert!(verified(&dir, &hash));
    fs::write(body.join("user"), "keep")?;
    assert!(remove(&dir, &hash).is_err());
    assert!(body.join("user").exists());
    let receipt = tmp.path().join("record");
    for raw in ["invalid".into(), format!("recovered-../bad {hash}")] {
        fs::write(&receipt, raw)?;
        assert!(previous(&receipt).is_err());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&receipt, body.join("link"))?;
        assert!(fingerprint(&body).is_err());
    }
    Ok(())
}
