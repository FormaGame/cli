use crate::manifest::{self, Manifest, Selection};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Cursor, Read, Write},
    path::Path,
};
use walkdir::WalkDir;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

mod split;

const LIMIT: u64 = 64 * 1024 * 1024;
const COUNT: usize = 4096;
const MANIFEST: &str = "package.toml";
type Entries = BTreeMap<String, Vec<u8>>;

fn bounded(reader: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    reader.take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "package size limit exceeded");
    Ok(data)
}

pub struct Project {
    manifest: Manifest,
    files: Entries,
}

impl Project {
    pub(crate) fn into_manifest(self) -> Manifest {
        self.manifest
    }
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn load(root: &Path) -> Result<Self> {
        ensure!(
            root.symlink_metadata()?.is_dir(),
            "expected real package directory"
        );
        let path = root.join(MANIFEST);
        ensure!(
            path.symlink_metadata()
                .context("expected package.toml")?
                .is_file(),
            "expected regular package.toml"
        );
        let data = bounded(File::open(path)?, 256 * 1024)
            .context("could not read package.toml (maximum 256 KiB)")?;
        let manifest = manifest::parse(&data)?;
        let selection = Selection::new(&manifest)?;
        let mut remaining = LIMIT - data.len() as u64;
        let mut files = BTreeMap::from([(MANIFEST.to_owned(), data)]);
        for item in WalkDir::new(root)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|e| {
                e.depth() == 0 || !manifest::excluded(&e.file_name().to_string_lossy())
            })
        {
            let entry = item?;
            ensure!(
                !entry.file_type().is_symlink(),
                "unexpected symlink {}",
                entry.path().display()
            );
            if entry.file_type().is_dir() {
                continue;
            }
            let name = entry
                .path()
                .strip_prefix(root)?
                .to_str()
                .context("invalid filename")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            if name == MANIFEST || !selection.contains(&name) {
                continue;
            }
            manifest::safe_path(&name)?;
            ensure!(
                entry.file_type().is_file() && files.len() < COUNT,
                "invalid entry or too many files"
            );
            let bytes = bounded(File::open(entry.path())?, remaining)?;
            remaining -= bytes.len() as u64;
            files.insert(name, bytes);
        }
        Self::checked(manifest, files)
    }

    fn checked(manifest: Manifest, files: Entries) -> Result<Self> {
        let selection = Selection::new(&manifest)?;
        let mut seen = BTreeSet::new();
        for name in files.keys() {
            manifest::safe_path(name)?;
            ensure!(selection.contains(name), "unexpected file {name}");
            ensure!(
                seen.insert(name.to_ascii_lowercase()),
                "case collision at {name}"
            );
        }
        for name in &seen {
            for (i, _) in name.match_indices('/') {
                ensure!(!seen.contains(&name[..i]), "file/directory collision");
            }
        }
        manifest.check_files(&files.keys().map(String::as_str).collect())?;
        let project = Self { manifest, files };
        if let Some(role) = &project.manifest.artifact_role {
            ensure!(
                project.projected_files(role)? == project.files,
                "invalid role-specific contents"
            );
        } else {
            let d = &project.manifest.distribution;
            if !d.client.is_empty() || !d.server.is_empty() || !d.shared.is_empty() {
                for role in ["client", "server"] {
                    project.projected_files(role)?;
                }
            }
        }
        Ok(project)
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files
            .iter()
            .map(|(name, data)| (name.as_str(), data.as_slice()))
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644);
        for (name, data) in &self.files {
            writer.start_file(name, options)?;
            writer.write_all(data)?;
        }
        Ok(writer.finish()?.into_inner())
    }

    pub(crate) fn checksum(&self) -> Result<String> {
        Ok(format!("{:x}", Sha256::digest(self.encode()?)))
    }

    pub(crate) fn stage(&self, root: &Path) -> Result<()> {
        fs::create_dir(root)?;
        for (name, bytes) in &self.files {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            File::create_new(path)?.write_all(bytes)?;
        }
        Ok(())
    }

    pub fn build(&self, root: &Path) -> Result<String> {
        self.check_distribution_secrets()?;
        self.write_archive(root, self.manifest.artifact_role.as_deref())
    }

    fn write_archive(&self, root: &Path, role: Option<&str>) -> Result<String> {
        let bytes = self.encode()?;
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let p = &self.manifest.package;
        let mut stem = format!("{}-{}", p.id, p.version);
        if let Some(role) = role {
            stem.push_str(&format!("-{role}"));
        }
        let dir = root.join("dist");
        if !dir.try_exists()? {
            fs::create_dir(&dir)?;
        }
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "expected a real dist directory"
        );
        let archive = format!("{stem}.forma");
        let checksum = format!("{stem}.sha256");
        let mut file = tempfile::NamedTempFile::new_in(&dir)?;
        file.write_all(&bytes)?;
        let mut sidecar = tempfile::NamedTempFile::new_in(&dir)?;
        writeln!(sidecar, "{hash}  {archive}")?;
        file.persist(dir.join(&archive))?;
        sidecar.persist(dir.join(checksum))?;
        Ok(format!("{hash}  dist/{archive}"))
    }

    pub fn inspect(path: &Path) -> Result<Self> {
        let bytes = bounded(File::open(path)?, LIMIT + 5 * 1024 * 1024)?;
        Self::inspect_bytes(&bytes)
    }

    pub(crate) fn inspect_bytes(bytes: &[u8]) -> Result<Self> {
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
        ensure!(zip.len() <= COUNT, "too many entries");
        let mut remaining = LIMIT;
        let mut files = BTreeMap::new();
        for i in 0..zip.len() {
            let entry = zip.by_index(i)?;
            let name = entry.name().to_owned();
            manifest::safe_path(&name)?;
            ensure!(
                entry.compression() == zip::CompressionMethod::Stored && !entry.is_symlink(),
                "unsupported entry"
            );
            let limit = if name == MANIFEST {
                remaining.min(256 * 1024)
            } else {
                remaining
            };
            let data = bounded(entry, limit)?;
            remaining -= data.len() as u64;
            files.insert(name, data);
        }
        let manifest = manifest::parse(files.get(MANIFEST).context("missing package.toml")?)?;
        let project = Self::checked(manifest, files)?;
        // ZIP readers can collapse duplicate names. Require the precise canonical encoding.
        ensure!(
            project.encode()? == bytes,
            "noncanonical or damaged archive"
        );
        Ok(project)
    }
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.files.keys()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_collisions_even_on_case_insensitive_hosts() {
        let source = b"schema=1\n[package]\nid='test.sample'\nname='Sample'\nversion='1.0.0'\ntype='resource'";
        for path in ["client/Main.lua", "client/main.lua/other"] {
            let files = BTreeMap::from([
                (MANIFEST.into(), source.to_vec()),
                ("client/main.lua".into(), vec![]),
                (path.into(), vec![]),
            ]);
            assert!(Project::checked(manifest::parse(source).unwrap(), files).is_err());
        }
    }
}
