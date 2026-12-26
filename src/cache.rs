use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(crate) const META: u64 = 2 * 1024 * 1024;
pub(crate) const ARCHIVE: u64 = 69 * 1024 * 1024;
pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub(crate) fn valid(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

pub(crate) struct Cache(PathBuf);
impl Cache {
    pub fn open() -> Result<Self> {
        let base = if let Some(path) = env::var_os("FORMA_CACHE_DIR") {
            PathBuf::from(path)
        } else if cfg!(windows) {
            PathBuf::from(env::var_os("LOCALAPPDATA").context("missing LOCALAPPDATA")?)
                .join("Forma/Cache")
        } else {
            let home = PathBuf::from(env::var_os("HOME").context("missing HOME")?);
            if cfg!(target_os = "macos") {
                home.join("Library/Caches/forma")
            } else {
                env::var_os("XDG_CACHE_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".cache"))
                    .join("forma")
            }
        };
        Self::at(&base)
    }
    pub(crate) fn at(base: &Path) -> Result<Self> {
        let root = base.join("registry-v1");
        fs::create_dir_all(&root)?;
        ensure!(root.symlink_metadata()?.is_dir(), "unsafe cache directory");
        Ok(Self(root))
    }
    pub fn read(&self, key: &str, meta: bool) -> Result<Vec<u8>> {
        ensure!(valid(key), "invalid cache key");
        let file = self
            .0
            .join(format!("{key}.{}", if meta { "metadata" } else { "forma" }));
        ensure!(file.symlink_metadata()?.is_file(), "unsafe cache entry");
        let mut f = fs::File::open(file)?;
        let mut header = [0; 64];
        let expected = if meta {
            f.read_exact(&mut header)?;
            std::str::from_utf8(&header)?
        } else {
            key
        };
        let limit = if meta { META } else { ARCHIVE };
        let mut data = Vec::new();
        f.take(limit + 1).read_to_end(&mut data)?;
        ensure!(
            data.len() as u64 <= limit && digest(&data) == expected,
            "cache checksum mismatch"
        );
        Ok(data)
    }
    pub fn put(&self, key: &str, data: &[u8], meta: bool) -> Result<()> {
        ensure!(valid(key), "invalid cache key");
        let mut f = tempfile::NamedTempFile::new_in(&self.0)?;
        if meta {
            f.write_all(digest(data).as_bytes())?;
        }
        f.write_all(data)?;
        f.persist(
            self.0
                .join(format!("{key}.{}", if meta { "metadata" } else { "forma" })),
        )?;
        let limit =
            env::var("FORMA_CACHE_MAX_BYTES").map_or(Ok(1024u64 * 1024 * 1024), |v| v.parse())?;
        let entries = self.entries()?;
        let mut total: u64 = entries.iter().map(|(_, m)| m.len()).sum();
        for (path, m) in entries {
            if total <= limit {
                break;
            }
            fs::remove_file(path)?;
            total -= m.len();
        }
        Ok(())
    }
    fn entries(&self) -> Result<Vec<(PathBuf, fs::Metadata)>> {
        let mut entries = vec![];
        for entry in fs::read_dir(&self.0)? {
            let path = entry?.path();
            let m = path.symlink_metadata()?;
            if m.is_file() && parts(&path).is_some() {
                entries.push((path, m));
            }
        }
        entries.sort_by_key(|(_, m)| m.modified().ok());
        Ok(entries)
    }
}

fn parts(path: &Path) -> Option<(&str, bool)> {
    let (key, ext) = path.file_name()?.to_str()?.split_once('.')?;
    (valid(key) && matches!(ext, "metadata" | "forma")).then_some((key, ext == "metadata"))
}

#[derive(clap::Subcommand)]
pub enum Action {
    Info,
    List,
    Verify,
    Clean,
}
pub fn run(action: Action) -> Result<()> {
    let cache = Cache::open()?;
    let entries = cache.entries()?;
    println!(
        "{} entries, {} bytes in {}",
        entries.len(),
        entries.iter().map(|(_, m)| m.len()).sum::<u64>(),
        cache.0.display()
    );
    for (path, m) in entries {
        let (key, meta) = parts(&path).unwrap();
        match action {
            Action::Info => (),
            Action::List => println!("{} {}", path.display(), m.len()),
            Action::Clean => fs::remove_file(path)?,
            Action::Verify => {
                let data = cache
                    .read(key, meta)
                    .with_context(|| format!("invalid cache entry {key}"))?;
                if meta {
                    toml::from_str::<toml::Value>(std::str::from_utf8(&data)?)?;
                } else {
                    crate::archive::Project::inspect_bytes(&data)?;
                }
            }
        }
    }
    Ok(())
}
