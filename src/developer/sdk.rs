use crate::signing::read;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(clap::Subcommand)]
pub enum Action {
    /// Register a local checkout in place and select it
    Install {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    List,
    Info,
    Use {
        version: String,
    },
    Remove {
        version: String,
    },
    /// Copy selected annotations into this project's ignored .forma folder
    Link,
}
#[derive(Default, Serialize, Deserialize)]
struct Config {
    selected: Option<String>,
    installations: BTreeMap<String, PathBuf>,
}

fn location() -> Result<PathBuf> {
    let home = || {
        env::var_os("HOME")
            .map(PathBuf::from)
            .context("missing HOME")
    };
    let base = if let Some(path) = env::var_os("FORMA_DATA_DIR") {
        PathBuf::from(path)
    } else if cfg!(windows) {
        PathBuf::from(env::var_os("LOCALAPPDATA").context("missing LOCALAPPDATA")?).join("Forma")
    } else if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support/Forma")
    } else {
        env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or(home()?.join(".local/share"))
            .join("forma")
    };
    ensure!(base.is_absolute(), "expected absolute SDK data directory");
    Ok(base.join("sdks.json"))
}
fn config() -> Result<Config> {
    let path = location()?;
    if !path.try_exists()? {
        return Ok(Config::default());
    }
    serde_json::from_slice(&read(&path, 1024 * 1024)?).context("invalid SDK configuration")
}
pub(super) struct Sdk {
    pub version: String,
    pub api: serde_json::Value,
    annotations: Vec<u8>,
}
impl Sdk {
    fn load(path: &Path) -> Result<Self> {
        let version =
            String::from_utf8(read(&path.join("VERSION"), 128).context("missing SDK VERSION")?)?
                .trim()
                .to_owned();
        semver::Version::parse(&version)?;
        let api: serde_json::Value =
            serde_json::from_slice(&read(&path.join("schemas/api.json"), 1024 * 1024)?)?;
        ensure!(
            api["version"] == version
                && api["lua"] == "5.4"
                && ["Log", "Commands", "Resources"]
                    .iter()
                    .all(|&ns| api["namespaces"][ns]
                        .as_array()
                        .is_some_and(|funcs| !funcs.is_empty()
                            && funcs.iter().all(|entry| entry["name"].is_string()))),
            "incompatible SDK contract"
        );
        let annotations = read(&path.join("lua/library/forma.lua"), 4 * 1024 * 1024)
            .context("missing LuaLS annotations")?;
        ensure!(
            annotations.starts_with(b"---@meta"),
            "invalid LuaLS annotations"
        );
        Ok(Self {
            version,
            api,
            annotations,
        })
    }
    pub fn linked(&self) -> bool {
        let dir = Path::new(".forma");
        !dir.is_symlink()
            && read(&dir.join("forma.lua"), 4 * 1024 * 1024)
                .is_ok_and(|bytes| bytes == self.annotations)
    }
    pub fn compatible(&self) -> bool {
        semver::VersionReq::parse("^0.1")
            .unwrap()
            .matches(&semver::Version::parse(&self.version).unwrap())
    }
}
pub(super) fn current() -> Result<Option<Sdk>> {
    let c = config()?;
    let Some(key) = c.selected else {
        return Ok(None);
    };
    let sdk = Sdk::load(
        c.installations
            .get(&key)
            .context("missing SDK registration")?,
    )?;
    ensure!(
        sdk.version == key,
        "SDK checkout version changed. Reinstall it"
    );
    Ok(Some(sdk))
}
pub(super) fn link(root: &Path, sdk: &Sdk) -> Result<()> {
    ensure!(sdk.compatible(), "select a compatible 0.1.x SDK");
    let dir = root.join(".forma");
    if !dir.try_exists()? {
        fs::create_dir(&dir)?;
    }
    ensure!(dir.symlink_metadata()?.is_dir(), "unsafe .forma directory");
    let dest = dir.join("forma.lua");
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&sdk.annotations)?;
    tmp.persist(dest)?;
    Ok(())
}
pub fn run(cmd: Action) -> Result<()> {
    let mut c = config()?;
    match cmd {
        Action::Install { path } => {
            let path = path.canonicalize()?;
            let version = Sdk::load(&path)?.version;
            c.installations.insert(version.clone(), path);
            c.selected = Some(version);
        }
        Action::List => {
            for (v, p) in c.installations {
                println!(
                    "{} {v} {}",
                    if c.selected.as_ref() == Some(&v) {
                        "*"
                    } else {
                        " "
                    },
                    p.display()
                )
            }
            return Ok(());
        }
        Action::Use { version } => {
            let p = c.installations.get(&version).context("SDK not installed")?;
            ensure!(Sdk::load(p)?.version == version, "version changed");
            c.selected = Some(version);
        }
        Action::Remove { version } => {
            c.installations
                .remove(&version)
                .context("SDK not installed")?;
            if c.selected.as_ref() == Some(&version) {
                c.selected = None;
            }
        }
        Action::Info | Action::Link => {
            let sdk = current()?.context("run forma sdk install --path <SDK>")?;
            if matches!(cmd, Action::Link) {
                crate::archive::Project::load(Path::new("."))?;
                link(Path::new("."), &sdk)?;
                println!("Include .forma/forma.lua in workspace.library in .luarc.json");
            }
            println!(
                "SDK {} · Lua 5.4 · {}",
                sdk.version,
                c.installations[&sdk.version].join("lua/library").display()
            );
            return Ok(());
        }
    }
    let path = location()?;
    let base = path.parent().unwrap();
    fs::create_dir_all(base)?;
    let mut tmp = tempfile::NamedTempFile::new_in(base)?;
    serde_json::to_writer_pretty(&mut tmp, &c)?;
    tmp.persist(path)?;
    println!("Selected SDK: {}", c.selected.as_deref().unwrap_or("none"));
    Ok(())
}
