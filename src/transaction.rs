//! A same-filesystem rename journal. Only the active directory needs recovery.
use crate::{archive::Project, package_id, resolver::Pin};
use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
use tempfile::TempDir;
use walkdir::WalkDir;

const ACTIVE: &str = ".forma/active";
fn directory(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        fs::create_dir(path)?;
    }
    ensure!(
        path.symlink_metadata()?.is_dir(),
        "expected real directory {}",
        path.display()
    );
    Ok(())
}

pub(crate) fn lock() -> Result<File> {
    directory(Path::new(".forma"))?;
    ensure!(
        !Path::new(".forma/install.guard").is_symlink(),
        "unsafe install guard"
    );
    let guard = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(".forma/install.guard")?;
    guard
        .try_lock()
        .context("another Forma operation is active")?;
    Ok(guard)
}
pub fn begin() -> Result<File> {
    let guard = lock()?;
    ensure!(
        !Path::new(ACTIVE).is_symlink(),
        "unsafe transaction directory"
    );
    if Path::new(ACTIVE).try_exists()? {
        ensure!(
            fs::symlink_metadata(ACTIVE)?.is_dir(),
            "invalid pending transaction"
        );
        if fs::read_dir(ACTIVE)?.next().is_none() {
            fs::remove_dir(ACTIVE)?;
        } else {
            rollback(Path::new(ACTIVE)).context("could not recover prior installation. Preserve .forma/active and inspect its targets and backups before retrying")?;
        }
        eprintln!("Recovered interrupted installation");
    }
    Ok(guard)
}

pub struct Stage {
    temp: TempDir,
    targets: Vec<String>,
}

pub(crate) fn verify_installed(pin: &Pin, path: &Path) -> Result<Project> {
    ensure!(path.symlink_metadata()?.is_dir(), "unsafe resource path");
    let project = Project::load(path).with_context(|| {
        format!(
            "missing or invalid installed files for {}. Run forma repair --dry-run",
            pin.id
        )
    })?;
    ensure!(
        project.checksum()? == pin.checksum,
        "modified installed resource {}. Run forma repair --dry-run",
        pin.id
    );
    // Project loading filters unselected files. Never discard such user additions.
    let mut count = 0;
    for entry in WalkDir::new(path) {
        let entry = entry?;
        if entry.file_type().is_dir() {
            ensure!(
                fs::read_dir(entry.path())?.next().is_some(),
                "unexpected empty directory in {}",
                pin.id
            );
        } else {
            ensure!(entry.file_type().is_file(), "unexpected link in {}", pin.id);
            count += 1;
        }
    }
    ensure!(
        count == project.names().count(),
        "extra files in {}",
        pin.id
    );
    Ok(project)
}

impl Stage {
    pub fn new() -> Result<Self> {
        let temp = tempfile::Builder::new()
            .prefix("installation-")
            .tempdir_in(".forma")?;
        for sub in ["new", "old", "absent"] {
            fs::create_dir_all(temp.path().join(sub).join("resources"))?;
        }
        Ok(Self {
            temp,
            targets: vec![],
        })
    }
    pub fn write(&mut self, name: &str, text: &str) -> Result<()> {
        fs::write(self.temp.path().join("new").join(name), text)?;
        self.targets.push(name.into());
        Ok(())
    }
    pub fn remove_resource(&mut self, pin: &Pin) -> Result<()> {
        directory(Path::new("resources"))?;
        let name = format!("resources/{}", pin.id);
        if Path::new(&name).try_exists()? {
            verify_installed(pin, Path::new(&name))?;
            self.targets.push(name);
        }
        Ok(())
    }
    pub fn install(&mut self, pin: &Pin, previous: Option<&Pin>, project: &Project) -> Result<()> {
        directory(Path::new("resources"))?;
        let name = format!("resources/{}", pin.id);
        if Path::new(&name).try_exists()? {
            let old = previous.context(format!("refusing to overwrite unmanaged {name}. Restore the original forma.lock or move this directory to a safe backup first"))?;
            verify_installed(old, Path::new(&name))?;
            if old.checksum == pin.checksum {
                return Ok(());
            }
        }
        project.stage(&self.temp.path().join("new").join(&name))?;
        self.targets.push(name);
        Ok(())
    }
    pub fn repair(&mut self, pin: &Pin, project: &Project) -> Result<()> {
        directory(Path::new("resources"))?;
        let name = format!("resources/{}", pin.id);
        let path = Path::new(&name);
        ensure!(
            !path.is_symlink() && (!path.try_exists()? || path.is_dir()),
            "unsafe repair destination"
        );
        project.stage(&self.temp.path().join("new").join(&name))?;
        self.targets.push(name);
        Ok(())
    }
    pub fn commit(self) -> Result<()> {
        self.finish(false)
    }
    pub fn finish(self, retain: bool) -> Result<()> {
        self.apply(retain, false, || Ok(()))
    }
    pub fn confirm(self, retain: bool, accept: impl FnOnce() -> Result<()>) -> Result<()> {
        self.apply(retain, true, accept)
    }
    fn apply(self, retain: bool, track: bool, accept: impl FnOnce() -> Result<()>) -> Result<()> {
        if self.targets.is_empty() {
            return Ok(());
        }
        fs::write(self.temp.path().join("targets"), self.targets.join("\n"))?;
        let digest = track
            .then(|| crate::developer::recovery::fingerprint(self.temp.path()))
            .transpose()?;
        let active = Path::new(ACTIVE);
        fs::rename(self.temp.path(), active)?;
        let result = (|| -> Result<()> {
            for name in self.targets {
                swap(active, Path::new(&name))?;
            }
            accept()?;
            // Moving out of active is the commit point.
            fs::rename(active, self.temp.path())?;
            Ok(())
        })();
        if let Err(err) = result {
            let recovered = rollback(active).context("rollback pending, retry forma install")?;
            if let Some(hash) = digest
                && let Err(e) = crate::developer::recovery::retain(&recovered, &hash)
            {
                eprintln!("Recovery cleanup skipped. {e}");
            }
            return Err(err);
        }
        if retain {
            let backup = self.temp.keep().join("old");
            println!("Repair backup retained at {}", backup.display());
        }
        Ok(())
    }
}

fn swap(active: &Path, target: &Path) -> Result<()> {
    if target.try_exists()? {
        fs::rename(target, active.join("old").join(target))?;
    } else {
        ensure!(!target.is_symlink(), "refusing dangling link");
        File::create_new(active.join("absent").join(target))?;
    }
    let staged = active.join("new").join(target);
    if staged.try_exists()? {
        fs::rename(staged, target)?;
    }
    Ok(())
}

fn rollback(active: &Path) -> Result<PathBuf> {
    // Validate the whole journal before the first rename. Never traverse a
    // redirected backup or staging directory during crash recovery.
    let journal = active.join("targets");
    let meta = journal.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= 1024 * 1024,
        "invalid transaction journal"
    );
    let targets = fs::read_to_string(journal)?;
    ensure!(!targets.trim().is_empty(), "empty transaction journal");
    for part in ["old", "new", "absent"] {
        let dir = active.join(part);
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "invalid journal directory"
        );
        let resources = dir.join("resources");
        if resources.try_exists()? || resources.is_symlink() {
            ensure!(
                resources.symlink_metadata()?.is_dir(),
                "unsafe journal resources"
            );
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    for name in targets.lines() {
        ensure!(seen.insert(name), "duplicate transaction target");
        if let Some(id) = name.strip_prefix("resources/") {
            package_id(id)?;
            directory(Path::new("resources"))?;
        } else {
            ensure!(
                matches!(name, "experience.toml" | "forma.toml" | "forma.lock"),
                "invalid journal target"
            );
        }
        let old = active.join("old").join(name);
        let absent = active.join("absent").join(name);
        let staged = active.join("new").join(name);
        ensure!(
            !old.is_symlink() && !absent.is_symlink() && !staged.is_symlink(),
            "unsafe journal entry"
        );
        ensure!(
            !(old.try_exists()? && absent.try_exists()?),
            "inconsistent journal"
        );
        if absent.try_exists()? {
            let m = absent.symlink_metadata()?;
            ensure!(m.is_file() && m.len() == 0, "invalid absent marker");
        }
        if old.try_exists()? || absent.try_exists()? {
            ensure!(
                !Path::new(name).is_symlink()
                    && !(Path::new(name).try_exists()? && staged.try_exists()?),
                "unexpected recovery conflict"
            );
        }
    }
    for name in targets.lines().rev() {
        let target = PathBuf::from(name);
        let old = active.join("old").join(name);
        let absent = active.join("absent").join(name);
        if old.try_exists()? || absent.try_exists()? {
            if target.try_exists()? {
                let staged = active.join("new").join(name);
                ensure!(!staged.try_exists()?, "unexpected recovery conflict");
                fs::rename(&target, staged)?;
            }
            if old.try_exists()? {
                fs::rename(old, target)?;
            }
        }
    }
    // After a crash even a syntactically valid journal may contain user data.
    // Keep displaced files and unknown entries available for manual inspection.
    let recovered = tempfile::Builder::new()
        .prefix("recovered-")
        .tempdir_in(active.parent().unwrap())?;
    fs::rename(active, recovered.path().join("rolled-back"))?;
    let dir = recovered.keep();
    eprintln!("Recovery location {}", dir.display());
    Ok(dir)
}

#[test]
fn rejected_reload_restores_installed_tree_and_lock() -> Result<()> {
    // Only the isolated child runs the relative-path transaction.
    if std::env::var_os("FORMA_TRANSACTION_CHILD").is_none() {
        let tmp = tempfile::tempdir()?;
        let tempfile_profile = tempfile::tempdir()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "transaction::rejected_reload_restores_installed_tree_and_lock",
            ])
            .current_dir(tmp.path())
            .env("FORMA_DATA_DIR", tempfile_profile.path())
            .env("FORMA_TRANSACTION_CHILD", "1")
            .status()?;
        ensure!(status.success(), "transaction test failed");
        return Ok(());
    }
    fs::create_dir("resources")?;
    fs::create_dir("resources/demo.hello")?;
    fs::write("resources/demo.hello/main.lua", "previous")?;
    fs::File::create_new("forma.lock")?.write_all(b"previous")?;
    use std::io::Write;
    fs::write("experience.toml", "schema = 1\n")?;
    fs::create_dir(".forma")?;
    fs::create_dir(".forma/recovered-user")?;
    fs::write(".forma/recovered-user/notes", "keep")?;
    for _ in 0..4 {
        let _guard = begin()?;
        let mut tx = Stage::new()?;
        let dir = tx.temp.path().join("new/resources/demo.hello");
        fs::create_dir(&dir)?;
        fs::write(dir.join("main.lua"), "next")?;
        tx.targets.push("resources/demo.hello".into());
        tx.write("forma.lock", "next")?;
        let err = tx
            .confirm(false, || {
                assert_eq!(fs::read_to_string("forma.lock")?, "next");
                assert_eq!(fs::read_to_string("resources/demo.hello/main.lua")?, "next");
                anyhow::bail!("reload_failed")
            })
            .unwrap_err();
        assert_eq!(err.to_string(), "reload_failed");
        assert_eq!(fs::read_to_string("forma.lock")?, "previous");
        assert_eq!(
            fs::read_to_string("resources/demo.hello/main.lua")?,
            "previous"
        );
        assert!(crate::developer::recovery::clean(false).is_err());
    }
    let count = || {
        fs::read_dir(".forma")
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("recovered-"))
            .count()
    };
    assert_eq!(count(), 2);
    crate::developer::recovery::clean(true)?;
    assert_eq!(count(), 2);
    crate::developer::recovery::clean(false)?;
    assert_eq!(count(), 1);
    assert_eq!(fs::read_to_string(".forma/recovered-user/notes")?, "keep");
    Ok(())
}
