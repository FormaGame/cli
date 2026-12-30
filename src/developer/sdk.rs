pub(super) mod archive;
mod editor;
mod github;
pub(crate) mod manifest;
pub(super) mod store;
#[cfg(test)]
mod tests;
use crate::signing::read;
use anyhow::{Context, Result, ensure};
pub(super) use editor::link;
use github::Github;
use manifest::{Receipt, Trust, VERSION};
use serde_json::json;
use std::{
    env,
    path::{Path, PathBuf},
};
use store::{Selection, Store};

#[derive(clap::Args)]
pub struct Args {
    #[arg(long, global = true)]
    json: bool,
    #[arg(long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    action: Action,
}
#[derive(clap::Subcommand)]
enum Action {
    /// Install an official signed SDK or register an explicit development checkout
    Install {
        #[arg(long,conflicts_with_all=["version","runtime","offline"])]
        path: Option<PathBuf>,

        #[arg(long)]
        version: Option<String>,
        /// Target runtime version. Defaults to the Framework 1.0.0
        #[arg(long)]
        runtime: Option<semver::Version>,
    },
    /// List installations or discover published releases
    List {
        #[arg(long, conflicts_with = "offline")]
        available: bool,
    },
    /// Verify and describe the selected SDK
    Info,
    /// Select the installed Framework SDK
    Use { version: String },
    /// Ensure the locked Framework SDK is installed
    Update,
    /// Remove a managed install or forget a local checkout, retaining cached releases
    Remove { version: String },
    /// Restore the selected SDK and project declarations
    Repair { version: Option<String> },
    /// Refresh editor declarations in the current project
    Link,
}
pub(super) fn location() -> Result<PathBuf> {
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
    Ok(base.join("framework-1"))
}
pub(super) struct Sdk {
    pub version: String,
    pub api: serde_json::Value,
    receipt: Option<Receipt>,
    annotations: Vec<u8>,
    webui: Vec<u8>,
    pub root: PathBuf,
}
impl Sdk {
    fn load(path: &Path) -> Result<Self> {
        let version =
            String::from_utf8(read(&path.join("VERSION"), 128).context("missing SDK VERSION")?)?
                .trim()
                .to_owned();
        manifest::release(&version)?;
        let source = !store::safe(&path.join("descriptors"))?;
        if !source {
            archive::verify_tree(path)?;
        }
        archive::verify_contract(|n| archive::file(path, n), source)?;
        let webui = archive::file(
            path,
            if source {
                "contract/v1/generated/forma.d.ts"
            } else {
                "webui/forma.d.ts"
            },
        )?;
        let api: serde_json::Value =
            manifest::object(&read(&path.join("schemas/api.json"), 4 << 20)?)?;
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
            receipt: None,
            annotations,
            webui,
            root: path.to_owned(),
        })
    }

    pub fn check_runtime(&self, p: &crate::archive::Project) -> Result<()> {
        let package = &p.manifest().package;
        let approved = self.api["capabilities"]
            .as_array()
            .context("missing SDK capabilities")?;
        for cap in &package.capabilities {
            ensure!(
                approved.iter().any(|v| v.as_str() == Some(cap)),
                "unknown Framework capability {cap}. Review the SDK migration guide"
            );
        }
        if let Some(req) = &package.runtime {
            ensure!(
                semver::VersionReq::parse(req)?.matches(&semver::Version::parse(self.contract())?),
                "project runtime {req} excludes Framework 1.0.0. Preserve the lock and migrate scripts, capabilities and the runtime range in a separate copy"
            );
        }
        Ok(())
    }
    pub fn linked(&self) -> bool {
        editor::linked(Path::new("."), self)
    }
    pub fn compatible(&self) -> bool {
        self.version == VERSION
    }
    pub fn contract(&self) -> &str {
        self.api["version"].as_str().unwrap()
    }
    pub fn source(&self) -> &str {
        if self.receipt.is_some() {
            "official · signature and integrity verified"
        } else {
            "local · fingerprint checked, no production signature"
        }
    }
    fn runtime(&self) -> String {
        self.receipt
            .as_ref()
            .map(|r| r.manifest.compatibility.runtime.clone())
            .unwrap_or_else(|| format!("^{}", self.contract()))
    }
    fn info(&self) -> serde_json::Value {
        let official = self.receipt.as_ref().map(|r| &r.manifest);
        json!({
            "release":self.version,
            "contract":self.contract(),
            "fingerprint":manifest::FINGERPRINT,
            "source":if official.is_some(){"official"}else{"local"},
            "verified":official.is_some(),
            "runtime":self.runtime(),
            "lua":"5.4",
            "signing_key":self.receipt.as_ref().map(|r| &r.key_id),
            "source_commit":official.map(|m| &m.source.commit),
        })
    }
}
fn open() -> Result<Store> {
    Store::open(location()?, Trust::default())
}
pub(super) fn configured_client() -> Result<Option<PathBuf>> {
    Ok(open()?.config.client)
}
pub(super) fn set_client(path: PathBuf) -> Result<()> {
    let mut s = open()?;
    s.config.client = Some(path);
    s.save()
}
pub(super) fn clear_client() -> Result<()> {
    let mut s = open()?;
    if s.config.client.take().is_some() {
        s.save()?;
    }
    Ok(())
}
pub(super) fn default_version() -> Result<Option<String>> {
    Ok(open()?.config.selected)
}
fn project() -> Result<bool> {
    Ok(Path::new("package.toml").is_file() || crate::local::experience_file()?.is_some())
}
fn pin() -> Result<Option<String>> {
    let p = Path::new(".forma-sdk-version");
    if !project()? || !store::safe(p)? {
        return Ok(None);
    }
    let v = String::from_utf8(read(p, 128)?)?.trim().to_owned();
    manifest::release(&v)?;
    Ok(Some(v))
}
pub(super) fn current() -> Result<Option<Sdk>> {
    let s = open()?;
    let pinned = pin()?;
    pinned
        .or_else(|| s.config.selected.clone())
        .map(|v| s.load(&v))
        .transpose()
}
fn ensure_install(
    s: &mut Store,
    offline: bool,
    target: Option<&semver::Version>,
) -> Result<String> {
    if let Some(t) = target {
        ensure!(
            semver::VersionReq::parse("^1.0.0")?.matches(t),
            "incompatible target runtime {t}"
        );
    }
    if s.config.installations.contains_key(VERSION) {
        s.load(VERSION)?;
        if s.config.selected.as_deref() != Some(VERSION) {
            s.config.selected = Some(VERSION.into());
            s.save()?;
        } else {
            s.refresh_editor()?;
        }
        return Ok(VERSION.into());
    }
    // Portable engineering kit: never use CWD or a project-supplied path.
    let bundled = env::current_exe()?
        .parent()
        .context("missing CLI parent")?
        .join("sdk/1.0.0");
    if store::safe(&bundled)? {
        archive::verify_tree(&bundled)?;
        register(s, bundled)
    } else {
        let cached = s.config.official.contains_key(VERSION);
        s.install(
            &Github::default(),
            Selection {
                exact: Some(VERSION),
                target,
                offline: offline || cached,
                repair: false,
            },
        )
    }
}
fn register(s: &mut Store, path: PathBuf) -> Result<String> {
    let path = path.canonicalize()?;
    ensure!(
        !path.starts_with(s.root.canonicalize()?.join("sdks")),
        "cannot register managed SDK as local"
    );
    let sdk = Sdk::load(&path)?;
    let v = sdk.version;
    ensure!(
        !s.config.official.contains_key(&v)
            && s.config.installations.get(&v).is_none_or(|p| p == &path),
        "Framework SDK already installed elsewhere. Use a fresh FORMA_DATA_DIR"
    );
    s.config.installations.insert(v.clone(), path);
    s.config.selected = Some(v.clone());
    s.save()?;
    Ok(v)
}
pub(super) fn required(offline: bool) -> Result<Sdk> {
    pin()?;
    let mut s = open()?;
    if !s.config.installations.contains_key(VERSION) {
        ensure_install(&mut s, offline, None)?;
    }
    s.load(VERSION)
}
pub fn run(args: Args, offline: bool) -> Result<()> {
    let result = execute(args.action, offline, args.json);
    if args.json && result.is_err() {
        println!(
            "{}",
            json!({"schema":1,"ok":false,"error":"SDK operation failed. Retry without --json for details"})
        );
    }
    if args.verbose {
        return result;
    }
    result.map_err(|e| {
        anyhow::anyhow!(
            "{}",
            e.chain()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(". ")
        )
    })
}
fn execute(action: Action, offline: bool, json: bool) -> Result<()> {
    let mut s = open()?;
    let http = Github::default();
    let mut output = json!({"schema":1,"ok":true});
    let mut lines = Vec::new();
    let refresh = !matches!(
        action,
        Action::List { .. } | Action::Remove { .. } | Action::Info
    );
    if refresh && project()? {
        s.editor = Some(PathBuf::from("."));
        s.project_pin = pin()?;
    }
    let mut show = None;
    match action {
        Action::Install {
            path: Some(path), ..
        } => {
            show = Some(register(&mut s, path)?);
        }
        Action::Install {
            path: None,
            version,
            runtime,
        } => {
            if let Some(v) = version {
                manifest::release(&v)?;
            }
            show = Some(ensure_install(&mut s, offline, runtime.as_ref())?);
        }
        Action::Update => {
            show = Some(ensure_install(&mut s, offline, None)?);
        }
        Action::Repair { version } => {
            let v = version
                .or(pin()?)
                .or_else(|| s.config.selected.clone())
                .context("run forma sdk install")?;
            ensure!(s.config.installations.contains_key(&v), "SDK not installed");
            if s.config.official.contains_key(&v) {
                s.install(
                    &http,
                    Selection {
                        exact: Some(&v),
                        target: None,
                        offline,
                        repair: true,
                    },
                )?;
            } else {
                s.refresh_editor()?;
            }
            show = Some(v);
        }
        Action::List { available } => {
            let mut entries = vec![];
            if available {
                for (v, _) in github::discover(&http, None)?.into_iter().rev() {
                    lines.push(format!("Published SDK {v}"));
                    entries.push(json!({"release":v.to_string()}));
                }
            } else {
                for (v, p) in &s.config.installations {
                    let source = if s.config.official.contains_key(v) {
                        "official"
                    } else {
                        "local (unverified)"
                    };
                    let selected = s.config.selected.as_ref() == Some(v);
                    lines.push(format!(
                        "{} {v} {source} {}",
                        if selected { "*" } else { " " },
                        p.display()
                    ));
                    entries.push(json!({"release":v,"source":source,"selected":selected,"path":p}));
                }
            }
            if entries.is_empty() {
                lines.push("No SDKs found. Run forma sdk install".into());
            }
            output["releases"] = json!(entries);
        }
        Action::Use { version } => {
            s.load(&version)?;
            s.config.selected = Some(version.clone());
            s.save()?;
            show = Some(version);
        }
        Action::Remove { version } => {
            s.remove(&version)?;
            lines.push(format!("Removed SDK registration {version}"));
        }
        Action::Info | Action::Link => {
            ensure!(
                !refresh || project()?,
                "run forma sdk link in a Forma project"
            );
            if refresh {
                s.refresh_editor()?;
            }
            show = Some(
                pin()?
                    .or_else(|| s.config.selected.clone())
                    .context("run forma sdk install")?,
            );
        }
    }
    if let Some(v) = show {
        let sdk = s.load(&v)?;
        output["sdk"] = sdk.info();
        lines.push(format!(
            "Forma SDK {v} · Contract {} · Lua 5.4\n{} · {} · runtime target {} (native availability unverified)",
            sdk.contract(), manifest::FINGERPRINT, sdk.source(), sdk.runtime()
        ));
        if refresh && s.editor.is_none() && sdk.compatible() {
            lines.push("Get started with forma new my-game".into());
        }
    }
    output["default"] = json!(s.config.selected);
    if json {
        println!("{output}")
    } else {
        println!(
            "{}\nDefault SDK: {}",
            lines.join("\n"),
            s.config.selected.as_deref().unwrap_or("none")
        );
    }
    Ok(())
}
