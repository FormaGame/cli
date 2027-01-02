use super::{
    Sdk,
    archive::{self, Files},
    github::{self, Assets, Transport},
    manifest::{self, MAX, Receipt, Trust},
};
use crate::{cache::digest, signing::read};
use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub transaction: String,
    pub selected: Option<String>,
    pub installations: BTreeMap<String, PathBuf>,
    // Receipts outlive removal so offline reinstall and digest continuity work.
    #[serde(default)]
    pub official: BTreeMap<String, Receipt>,
    #[serde(default)]
    pub client: Option<PathBuf>,
}
pub fn safe(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(meta) => {
            ensure!(!meta.is_symlink(), "refusing linked SDK or editor path");
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    meta.file_attributes() & 0x400 == 0,
                    "refusing Windows reparse point"
                );
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
pub fn directory(p: &Path) -> Result<()> {
    if !safe(p)? {
        fs::create_dir(p)?;
    }
    ensure!(safe(p)? && p.is_dir(), "expected regular directory");
    Ok(())
}
pub fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    ensure!(
        !safe(path)? || path.symlink_metadata()?.is_file(),
        "expected regular output file"
    );
    let mut f = NamedTempFile::new_in(path.parent().unwrap())?;
    f.write_all(bytes)?;
    f.as_file().sync_all()?;
    f.persist(path).map_err(|e| e.error)?;
    Ok(())
}
pub struct Store {
    pub root: PathBuf,
    pub config: Config,
    pub trust: Trust,
    pub editor: Option<PathBuf>,
    pub project_pin: Option<String>,
    _guard: File,
}
pub struct Selection<'a> {
    pub exact: Option<&'a str>,
    pub target: Option<&'a Version>,
    pub offline: bool,
    pub repair: bool,
}
struct Verified {
    receipt: Receipt,
    files: Files,
    assets: Files,
}
impl Verified {
    fn check(receipt: Receipt, assets: Files) -> Result<Self> {
        let m = &receipt.manifest;
        let mut sums = String::new();
        for (name, data) in &assets {
            if name != "checksums.sha256" {
                sums.push_str(&format!("{}  {name}\n", digest(data)))
            }
        }
        ensure!(
            assets["checksums.sha256"] == sums.as_bytes(),
            "SDK checksums.sha256 mismatch"
        );
        let files = archive::unpack(m, &assets[&m.archive.filename])?;
        Ok(Self {
            receipt,
            assets,
            files,
        })
    }
}
// Engineering kits are approved as four exact files, independently of
// production release trust. Never accept another fixture-signed manifest.
pub(super) fn engineering_assets(path: &Path) -> Result<Option<Files>> {
    if !safe(path)? {
        return Ok(None);
    }
    let mut assets = Files::new();
    for (name, sha) in [
        (
            "manifest.sig",
            "34b6cbd339245a4fdd9a7ec2465b84ed77b4e64a802a373b8940a452e7880295",
        ),
        (
            "manifest.json",
            "767a4fc9eafe36cdb6a8d0c9bae21462e717f6ede7403b4df0af92e98ce405c3",
        ),
        (
            "checksums.sha256",
            "e2fc781e40d97c9e6c20a6a17d33d90305fe24c5bada9cd5dd95bfc6b3e6e144",
        ),
        ("forma-sdk-1.0.0.zip", manifest::ZIP_HASH),
    ] {
        let file = path.join(name);
        ensure!(safe(&file)?, "incomplete SDK kit: missing {name}");
        let bytes = read(&file, manifest::ARCHIVE_SIZE)?;
        ensure!(
            digest(&bytes) == sha,
            "invalid engineering SDK {name}. Restore the reviewed kit"
        );
        assets.insert(name.into(), bytes);
    }
    matches(path, &assets)?;
    let m: manifest::Manifest =
        serde_json::from_value(manifest::object(&assets["manifest.json"])?)?;
    m.validate(super::VERSION)?;
    Ok(Some(archive::unpack(&m, &assets[&m.archive.filename])?))
}
fn matches(dir: &Path, files: &Files) -> Result<()> {
    ensure!(safe(dir)? && dir.is_dir(), "missing SDK directory");
    let mut count = 0;
    for item in walkdir::WalkDir::new(dir)
        .follow_root_links(false)
        .min_depth(1)
    {
        let item = item?;
        let path = item.path();
        ensure!(safe(path)?, "unsafe SDK path");
        let rel = path
            .strip_prefix(dir)?
            .to_str()
            .context("invalid SDK path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        if item.file_type().is_dir() {
            ensure!(
                files.keys().any(|s| s.starts_with(&format!("{rel}/"))),
                "unexpected SDK folder"
            );
        } else {
            let expected = files.get(&rel).context("unexpected SDK file")?;
            ensure!(
                read(path, expected.len() as u64)? == *expected,
                "modified SDK file {rel}"
            );
            count += 1;
        }
    }
    ensure!(count == files.len(), "missing SDK files");
    Ok(())
}
impl Store {
    pub fn open(root: PathBuf, trust: Trust) -> Result<Self> {
        fs::create_dir_all(&root).context("cannot create Forma data directory")?;
        ensure!(safe(&root)?, "missing data root");
        let lock = root.join("sdk.guard");
        safe(&lock)?;
        let guard = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(lock)
            .context("cannot write Forma data directory")?;
        guard
            .lock()
            .context("another SDK operation is active. Retry shortly")?;
        let path = root.join("sdks.json");
        let config: Config = if safe(&path)? {
            serde_json::from_value(manifest::object(&read(&path, 1 << 20)?)?)
                .context("invalid sdks.json. Restore a backup")?
        } else {
            Config::default()
        };
        for (v, p) in &config.installations {
            if p.starts_with(root.join("sdks")) {
                ensure!(
                    config.official.contains_key(v),
                    "missing official SDK verification receipt. Restore sdks.json"
                );
            }
            Version::parse(v)?;
            ensure!(p.is_absolute(), "invalid SDK path");
        }
        for (v, r) in &config.official {
            r.manifest.validate(v)?;
        }
        if let Some(v) = &config.selected {
            ensure!(
                config.installations.contains_key(v),
                "missing selected SDK registration"
            );
        }
        let s = Self {
            root,
            trust,
            config,
            editor: None,
            project_pin: None,
            _guard: guard,
        };
        s.recover()?;
        Ok(s)
    }
    pub fn refresh_editor(&self) -> Result<()> {
        if let Some(root) = &self.editor
            && let Some(v) = self.project_pin.as_ref().or(self.config.selected.as_ref())
        {
            let sdk = self.load(v)?;
            super::editor::link(root, &sdk)?;
        }
        Ok(())
    }
    pub fn save(&self) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.config)?;
        ensure!(bytes.len() <= 1 << 20, "SDK registry too large");
        self.refresh_editor()?;
        atomic(&self.root.join("sdks.json"), &bytes)
    }
    fn path(&self, kind: &str, v: &str) -> Result<PathBuf> {
        manifest::release(v)?;
        let parent = self.root.join(kind);
        directory(&parent)?;
        let dir = parent.join("stable");
        directory(&dir)?;
        let p = dir.join(v);
        safe(&p)?;
        Ok(p)
    }
    pub(super) fn engineering(&self) -> Result<PathBuf> {
        let base = self.root.join("engineering");
        directory(&base)?;
        let target = base.join(manifest::ZIP_HASH);
        safe(&target)?;
        Ok(target)
    }

    // sdk.guard covers staging and registration. Nothing references a partial
    // tree, and a crash after rename leaves a reusable, independently pinned SDK.
    pub(super) fn provision(&self, bundled: &Path, repair: bool) -> Result<PathBuf> {
        let dest = self.engineering()?;
        let parent = dest.parent().unwrap();
        let damaged = safe(&dest)? && repair && archive::verify_tree(&dest).is_err();
        if !damaged && safe(&dest)? {
            archive::verify_tree(&dest).context("Damaged engineering SDK cache. Move the damaged digest directory aside and restore the verified kit")?;
            return Ok(dest);
        }
        let files = engineering_assets(&super::asset_path()?)?;
        if files.is_none() || safe(bundled)? {
            archive::verify_tree(bundled)?;
        }
        let required = 2 * manifest::ARCHIVE_SIZE;
        ensure!(
            crate::server::storage(parent)? >= required,
            "Not enough free space to stage SDK 1.0.0. Free at least {required} bytes"
        );
        let stage = tempfile::Builder::new()
            .prefix(".provision-")
            .tempdir_in(parent)?;
        for name in archive::NAMES {
            let path = stage.path().join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            let mut file = File::create_new(path)?;
            if let Some(files) = &files {
                file.write_all(&files[name])?;
            } else {
                file.write_all(&archive::file(bundled, name)?)?;
            }
            file.sync_all()?;
        }
        Sdk::load(stage.path())?;
        if damaged {
            // Preserve damaged files intact. A crash in this window leaves
            // only a missing (never partially verified) digest directory.
            let backup = tempfile::Builder::new()
                .prefix("damaged-")
                .tempdir_in(parent)?
                .keep();
            fs::rename(&dest, backup.join("previous"))?;
            eprintln!("Previous SDK preserved in {}", backup.display());
        }
        ensure!(
            !safe(&dest)?,
            "SDK destination appeared during provisioning"
        );
        fs::rename(stage.path(), &dest)?;
        Ok(dest)
    }

    fn cached(&self, v: &str) -> Result<Verified> {
        let receipt = self.config.official.get(v).context("SDK not cached")?;
        let dir = self.path("sdk-cache", v)?;
        let body = read(&dir.join("manifest.json"), 16384)?;
        let sig = read(&dir.join("manifest.sig"), 1024)?;
        let r = self.trust.verify(v, &body, &sig)?;
        ensure!(
            &r == receipt,
            "cached SDK provenance differs from verified registration"
        );
        let archive = &r.manifest.archive.filename;
        let assets = BTreeMap::from([
            ("manifest.json".into(), body),
            ("manifest.sig".into(), sig),
            (
                "checksums.sha256".into(),
                read(&dir.join("checksums.sha256"), 1024)?,
            ),
            (archive.clone(), read(&dir.join(archive), MAX)?),
        ]);
        matches(&dir, &assets)?;
        Verified::check(r, assets)
    }
    pub(in crate::developer) fn load(&self, v: &str) -> Result<Sdk> {
        let path = self
            .config
            .installations
            .get(v)
            .context("SDK not installed")?;
        if self.config.official.contains_key(v) {
            ensure!(
                *path == self.path("sdks", v)?,
                "invalid official SDK location"
            );
            let verified = self
                .cached(v)
                .context("SDK cache damaged. Run forma sdk repair")?;
            matches(path, &verified.files).context("SDK damaged. Run forma sdk repair")?;
            let mut sdk = Sdk::load(path)?;
            ensure!(
                sdk.version == verified.receipt.manifest.contract_version
                    && verified.receipt.manifest.compatible(None)?,
                "incompatible SDK contract or CLI build"
            );
            sdk.version = v.into();
            sdk.receipt = Some(verified.receipt);
            Ok(sdk)
        } else {
            let sdk = Sdk::load(path)?;
            ensure!(
                sdk.version == v,
                "SDK checkout version changed. Re-register with --path"
            );
            Ok(sdk)
        }
    }
    fn fetch(
        &self,
        http: &dyn Transport,
        v: &str,
        a: &Assets,
        target: Option<&Version>,
        repair: bool,
    ) -> Result<Option<Verified>> {
        let sig = a.fetch(http, "manifest.sig")?;
        let body = a.fetch(http, "manifest.json")?;
        let r = self.trust.verify(v, &body, &sig)?;
        let m = &r.manifest;
        let archive = &m.archive.filename;
        ensure!(
            a.size(archive)? == m.archive.size,
            "signed size differs from GitHub"
        );
        ensure!(
            github::commit(http, v)? == m.source.commit,
            "SDK tag commit mismatch"
        );
        if let Some(previous) = self.config.official.get(v) {
            ensure!(
                &r == previous,
                "conflicting SDK digest or provenance for {v}"
            );
        }
        if !m.compatible(target)? {
            return Ok(None);
        }
        let sums = a.fetch(http, "checksums.sha256")?;
        if self.config.official.contains_key(v) {
            match self.cached(v) {
                Ok(cached) => {
                    ensure!(
                        cached.assets["checksums.sha256"] == sums
                            && cached.assets["manifest.sig"] == sig,
                        "changed release checksums"
                    );
                    return Ok(Some(cached));
                }
                Err(e) if !repair => {
                    return Err(e.context("SDK cache damaged. Run forma sdk repair"));
                }
                Err(_) => {}
            }
        }
        let assets = BTreeMap::from([
            ("manifest.json".into(), body),
            ("manifest.sig".into(), sig),
            ("checksums.sha256".into(), sums),
            (archive.clone(), a.fetch(http, archive)?),
        ]);
        Ok(Some(Verified::check(r, assets)?))
    }
    pub fn install(&mut self, http: &dyn Transport, q: Selection<'_>) -> Result<String> {
        let mut releases = BTreeMap::new();
        if q.offline || q.repair {
            for v in self.config.official.keys() {
                let version = manifest::release(v)?;
                if q.exact.is_none_or(|s| s == v) {
                    releases.insert(version, None);
                }
            }
        }
        if q.repair
            && !q.offline
            && let Some(v) = q.exact
            && self.cached(v).is_err()
        {
            releases.clear();
        }
        if !q.offline && releases.is_empty() {
            for (v, a) in github::discover(http, q.exact)? {
                releases.insert(v, Some(a));
            }
        }
        ensure!(
            !releases.is_empty(),
            "no matching {} SDK release {}",
            "Framework 1.0.0",
            q.exact.unwrap_or(if q.offline {
                "in verified cache"
            } else {
                "on GitHub"
            })
        );
        for (version, assets) in releases.into_iter().rev() {
            let v = version.to_string();
            let data = if let Some(a) = assets {
                let Some(data) = self
                    .fetch(http, &v, &a, q.target, q.repair)
                    .with_context(|| format!("verifying SDK {v}"))?
                else {
                    continue;
                };
                data
            } else {
                let data = self
                    .cached(&v)
                    .context("cannot verify cached SDK. Run forma sdk repair online")?;
                if !data.receipt.manifest.compatible(q.target)? {
                    continue;
                }
                data
            };
            ensure!(
                !self.config.installations.contains_key(&v)
                    || self.config.official.contains_key(&v),
                "local SDK {v} already registered. Unregister it with forma sdk remove {v} first"
            );
            self.activate(&v, data, q.repair)?;
            return Ok(v);
        }
        bail!(
            "no compatible {} SDK for CLI {} and target runtime. Check forma doctor",
            "Framework 1.0.0",
            env!("CARGO_PKG_VERSION")
        )
    }
}

// The journal contains no caller-provided filesystem paths. A private sibling
// holds both the staged tree and any replaced tree until sdks.json commits.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: String,
    id: String,
    cache: bool,
    install: bool,
    remove: bool,
}
impl Store {
    fn journal(&self) -> PathBuf {
        self.root.join("sdk-transaction.json")
    }
    fn recover(&self) -> Result<()> {
        if !safe(&self.journal())? {
            return Ok(());
        }
        let j: Journal = serde_json::from_slice(&read(&self.journal(), 1024)?)?;
        ensure!(crate::cache::valid(&j.id), "invalid SDK transaction");
        self.finish(&j, self.config.transaction == j.id)
    }
    fn finish(&self, j: &Journal, committed: bool) -> Result<()> {
        for (kind, enabled) in [("sdks", j.install), ("sdk-cache", j.cache)] {
            if !enabled {
                continue;
            }
            let dest = self.path(kind, &j.version)?;
            let work = dest.with_file_name(format!(".stage-{}", j.id));
            if !safe(&work)? {
                continue;
            }
            let old = work.join("old");
            let new = work.join("new");
            if !committed {
                if safe(&work.join("ready"))? && !safe(&new)? && safe(&dest)? {
                    fs::rename(&dest, &new)?;
                }
                // Disarm rollback before restoring the backup. Recovery can itself
                // be interrupted while the work tree is being removed.
                if safe(&work.join("ready"))? {
                    fs::remove_file(work.join("ready"))?;
                }
                if safe(&old)? {
                    ensure!(!safe(&dest)?, "SDK rollback destination occupied");
                    fs::rename(&old, &dest)?;
                }
            }
            if committed && !j.remove && safe(&old)? {
                // Keep damaged files for review. Never discard user edits during repair.
                fs::rename(&old, dest.with_file_name(format!(".backup-{}", j.id)))?;
            }
            fs::remove_dir_all(work)?;
        }
        fs::remove_file(self.journal())?;
        Ok(())
    }
    fn swap(&self, j: &Journal, kind: &str, files: Option<&Files>, contract: &str) -> Result<()> {
        let dest = self.path(kind, &j.version)?;
        let work = dest.with_file_name(format!(".stage-{}", j.id));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut private = builder;
            private.mode(0o700);
            private
        };
        builder.create(&work)?;
        let new = work.join("new");
        if let Some(files) = files {
            builder.create(&new)?;
            for (name, bytes) in files {
                let path = new.join(name);
                fs::create_dir_all(path.parent().unwrap())?;
                let mut f = File::create_new(path)?;
                f.write_all(bytes)?;
                f.sync_all()?;
            }
            matches(&new, files)?;
            if kind == "sdks" {
                ensure!(
                    Sdk::load(&new)?.version == contract,
                    "staged SDK contract mismatch"
                );
            }
            File::create_new(work.join("ready"))?.sync_all()?;
        }
        if safe(&dest)? {
            fs::rename(&dest, work.join("old"))?;
        }
        if files.is_some() {
            fs::rename(new, dest)?;
        }
        Ok(())
    }
    fn transaction(
        &mut self,
        v: &str,
        cache: bool,
        install: bool,
        remove: bool,
        change: impl FnOnce(&mut Self, &Journal) -> Result<()>,
    ) -> Result<()> {
        use ring::rand::SecureRandom;
        let mut random = [0; 32];
        ring::rand::SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| anyhow::anyhow!("cannot initialize SDK transaction"))?;
        let j = Journal {
            version: v.into(),
            id: digest(&random),
            cache,
            install,
            remove,
        };
        let prior = serde_json::to_vec(&self.config)?;
        atomic(&self.journal(), &serde_json::to_vec(&j)?)?;
        self.config.transaction = j.id.clone();
        if let Err(e) = change(self, &j).and_then(|_| self.save()) {
            self.config = serde_json::from_slice(&prior)?;
            self.finish(&j, false)
                .context("SDK rollback pending. Close open files and retry")?;
            return Err(e);
        }
        if self.finish(&j, true).is_err() {
            eprintln!("SDK saved. Cleanup pending until next SDK command");
        }
        Ok(())
    }
    fn activate(&mut self, v: &str, data: Verified, repair: bool) -> Result<()> {
        let dest = self.path("sdks", v)?;
        let cache_dir = self.path("sdk-cache", v)?;
        let cache = matches(&cache_dir, &data.assets).is_err();
        let install = matches(&dest, &data.files).is_err();
        let known = self.config.official.contains_key(v);
        ensure!(
            self.config.installations.contains_key(v) || !safe(&dest)?,
            "unregistered SDK directory exists. Back it up and move it before installation"
        );
        ensure!(
            !cache || !safe(&cache_dir)? || (repair && known),
            "unexpected SDK cache contents. Run forma sdk repair"
        );
        ensure!(
            !install || !safe(&dest)? || (repair && known),
            "modified SDK. Run forma sdk repair"
        );
        if known && self.config.installations.contains_key(v) && !repair {
            ensure!(!install, "missing SDK. Run forma sdk repair");
        }
        let m = &data.receipt.manifest;
        let select = !repair;
        if !cache
            && !install
            && self.config.installations.contains_key(v)
            && (!select || self.config.selected.as_deref() == Some(v))
        {
            self.load(v)?;
            return self.refresh_editor();
        }
        let required =
            (u64::from(cache) + u64::from(install)) * (manifest::ARCHIVE_SIZE + (1 << 20));
        ensure!(
            crate::server::storage(&self.root)? >= required,
            "Insufficient free storage for atomic SDK installation ({required} bytes needed)"
        );
        self.transaction(v, cache, install, false, |s, j| {
            if cache {
                s.swap(j, "sdk-cache", Some(&data.assets), &m.contract_version)?;
            }
            if install {
                s.swap(j, "sdks", Some(&data.files), &m.contract_version)?;
            }
            ensure!(
                Sdk::load(&dest)?.version == m.contract_version,
                "SDK contract mismatch"
            );
            s.config.installations.insert(v.into(), dest);
            s.config.official.insert(v.into(), data.receipt.clone());
            if select {
                s.config.selected = Some(v.into());
            }
            Ok(())
        })
    }
    pub fn remove(&mut self, v: &str) -> Result<()> {
        let p = self
            .config
            .installations
            .get(v)
            .context("SDK not installed")?;
        let official = self.config.official.contains_key(v);
        if official {
            ensure!(*p == self.path("sdks", v)?, "unsafe SDK location");
            if safe(p)? {
                matches(p, &self.cached(v)?.files)
                    .context("modified SDK. Back up changes and run forma sdk repair")?;
            }
        }
        self.transaction(v, false, official, true, |s, j| {
            if official {
                s.swap(j, "sdks", None, "")?;
            }
            s.config.installations.remove(v);
            if s.config.selected.as_deref() == Some(v) {
                s.config.selected = None;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_install_rolls_back_on_next_open() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let s = Store::open(tmp.path().into(), Trust::default())?;
        let j = Journal {
            version: "1.0.0".into(),
            id: digest(b"test"),
            cache: true,
            install: false,
            remove: false,
        };
        let path = s.path("sdk-cache", &j.version)?;
        fs::create_dir(&path)?;
        fs::write(path.join("previous"), "kept")?;
        atomic(&s.journal(), &serde_json::to_vec(&j)?)?;
        s.swap(
            &j,
            "sdk-cache",
            Some(&Files::from([("incoming".into(), vec![1])])),
            "",
        )?;
        assert!(path.join("incoming").exists());
        drop(s);
        let reopened = Store::open(tmp.path().into(), Trust::default())?;
        assert_eq!(fs::read(path.join("previous"))?, b"kept");
        assert!(!path.join("incoming").exists() && !reopened.journal().exists());
        Ok(())
    }
}
