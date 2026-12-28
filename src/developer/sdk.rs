mod archive;
mod editor;
mod github;
mod manifest;
mod store;
#[cfg(test)]
mod tests;
use crate::signing::read;
use anyhow::{Context, Result, ensure};
pub(super) use editor::link;
use github::Github;
use manifest::{Channel, Receipt, Trust};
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
        #[arg(long,conflicts_with_all=["channel","version","runtime","offline"])]
        path: Option<PathBuf>,
        #[arg(long)]
        channel: Option<Channel>,
        #[arg(long)]
        version: Option<String>,
        /// Target runtime version. Defaults to the supported contract for the channel
        #[arg(long)]
        runtime: Option<semver::Version>,
    },
    /// List installations or discover published releases
    List {
        #[arg(long, conflicts_with = "offline")]
        available: bool,
        #[arg(long, requires = "available")]
        channel: Option<Channel>,
    },
    /// Verify and describe the selected SDK
    Info,
    /// Select an installed release (including explicitly installed candidates)
    Use { version: String },
    /// Install the newest compatible stable release
    Update,
    /// Remove a managed install or forget a local checkout, retaining cached releases
    Remove { version: String },
    /// Restore the selected SDK and project declarations
    Repair { version: Option<String> },
    /// Refresh editor declarations in the current project
    Link,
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
    Ok(base)
}
pub(super) struct Sdk {
    pub version: String,
    pub api: serde_json::Value,
    receipt: Option<Receipt>,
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
            manifest::object(&read(&path.join("schemas/api.json"), 1024 * 1024)?)?;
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
        })
    }

    pub fn check_runtime(&self, p: &crate::archive::Project) -> Result<()> {
        if let Some(req) = &p.manifest().package.runtime {
            ensure!(
                semver::VersionReq::parse(req)?.matches(&semver::Version::parse(self.contract())?),
                "project runtime incompatible with SDK. Select a compatible release with forma sdk use"
            );
        }
        Ok(())
    }
    pub fn linked(&self) -> bool {
        editor::linked(Path::new("."), self)
    }
    pub fn compatible(&self) -> bool {
        self.receipt.is_some()
            || semver::VersionReq::parse("^0.1")
                .unwrap()
                .matches(&semver::Version::parse(&self.version).unwrap())
    }
    pub fn contract(&self) -> &str {
        self.api["version"].as_str().unwrap()
    }
    pub fn stable(&self) -> bool {
        self.compatible()
            && self
                .receipt
                .as_ref()
                .is_none_or(|r| r.manifest.channel == Channel::Stable)
    }
    pub fn source(&self) -> &str {
        if self.receipt.is_some() {
            "official · signature and integrity verified"
        } else {
            "local · unverified"
        }
    }
    fn channel(&self) -> &str {
        self.receipt
            .as_ref()
            .map_or("local", |r| r.manifest.channel.name())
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
            "channel":self.channel(),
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
    if let Some(v) = &pinned
        && manifest::release(v)?.1 == Channel::Candidate
    {
        ensure!(
            s.config.selected.as_ref() == Some(v),
            "explicitly select candidate with forma sdk use {v}"
        );
    }
    pinned
        .or_else(|| s.config.selected.clone())
        .map(|v| s.load(&v))
        .transpose()
}
fn selection(channel: Option<Channel>, version: Option<&str>) -> Result<Channel> {
    let requested = version
        .map(manifest::release)
        .transpose()?
        .map(|(_, ch)| ch);
    let ch = channel.or(requested).unwrap_or_default();
    ensure!(
        requested.is_none_or(|r| r == ch),
        "SDK release conflicts with requested channel"
    );
    Ok(ch)
}
pub(super) fn install_stable(offline: bool) -> Result<Sdk> {
    let mut s = open()?;
    let v = s.install(
        &Github::default(),
        Selection {
            channel: Channel::Stable,
            exact: None,
            target: None,
            offline,
            repair: false,
        },
    )?;
    s.load(&v)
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
            let path = path.canonicalize()?;
            ensure!(
                !path.starts_with(s.root.canonicalize()?.join("sdks")),
                "cannot register a managed SDK as local"
            );
            let sdk = Sdk::load(&path)?;
            let v = sdk.version.clone();
            ensure!(
                !s.config.official.contains_key(&v)
                    && s.config.installations.get(&v).is_none_or(|p| p == &path),
                "SDK identity already occupied. Use a distinct local VERSION or remove the local registration first"
            );
            s.config.installations.insert(v.clone(), path);
            s.config.selected = Some(v.clone());
            s.save()?;
            show = Some(v);
        }
        Action::Install {
            path: None,
            channel,
            version,
            runtime,
        } => {
            let project_pin = pin()?;
            ensure!(
                version.is_none() || project_pin.is_none() || project_pin == version,
                "release conflicts with .forma-sdk-version. Install outside the project"
            );
            let exact = version.as_deref().or(project_pin.as_deref());
            let ch = selection(channel, exact)?;
            ensure!(
                ch == Channel::Stable || channel.is_some() || version.is_some(),
                "candidate project requires explicit --channel candidate"
            );
            show = Some(s.install(
                &http,
                Selection {
                    channel: ch,
                    exact,
                    target: runtime.as_ref(),
                    offline,
                    repair: false,
                },
            )?);
        }
        Action::Update => {
            ensure!(
                pin()?.is_none(),
                "project pins an SDK. Update outside this project"
            );
            show = Some(s.install(
                &http,
                Selection {
                    channel: Channel::Stable,
                    exact: None,
                    target: None,
                    offline,
                    repair: false,
                },
            )?);
        }
        Action::Repair { version } => {
            let v = version
                .or(pin()?)
                .or_else(|| s.config.selected.clone())
                .context("run forma sdk install")?;
            ensure!(s.config.installations.contains_key(&v), "SDK not installed");
            if let Some(r) = s.config.official.get(&v) {
                let channel = r.manifest.channel;
                s.install(
                    &http,
                    Selection {
                        channel,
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
        Action::List { available, channel } => {
            let mut entries = vec![];
            if available {
                for (v, _) in github::discover(&http, channel.unwrap_or_default(), None)?
                    .into_iter()
                    .rev()
                {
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
            sdk.contract(), sdk.channel(), sdk.source(), sdk.runtime()
        ));
        if refresh && s.editor.is_none() && sdk.stable() {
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
