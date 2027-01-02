mod check;
mod client;
pub(crate) mod recovery;
pub(crate) mod sdk;
pub(crate) mod session;
mod templates;
mod watch;
use anyhow::{Context, Result, ensure};
use std::{
    env,
    path::PathBuf,
    process::{Command, ExitCode},
};
use templates::Template;

#[derive(clap::Subcommand)]
pub enum Action {
    /// Inspect or remove verified obsolete reload data
    Clean {
        #[arg(long)]
        dry_run: bool,
    },
    /// Create a ready-to-run starter or choose a package template
    New {
        name: String,
        /// Run unattended (SDK resolution is automatic)
        #[arg(long)]
        non_interactive: bool,
        #[arg(long)]
        namespace: Option<String>,
        #[arg(long="type",alias="kind",value_parser=["resource","bundle"],conflicts_with="template")]
        kind: Option<String>,
        #[arg(long, value_enum)]
        template: Option<Template>,
    },
    /// Install, verify and manage Lua SDK releases
    Sdk(sdk::Args),
    /// Register, inspect and manage trusted Forma game clients
    Client(client::Args),
    /// Remember a trusted client executable for future launches
    Config {
        #[command(subcommand)]
        action: Config,
    },
    /// Inspect the local development environment
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Verify a package or installed experience without running Lua
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Launch a development client without changing installed files
    Run {
        #[arg(long)]
        client: Option<PathBuf>,
        #[arg(long)]
        experience: Option<PathBuf>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Launch a configured client and watch local sources (--once only refreshes unless --client is supplied)
    Dev {
        #[arg(long)]
        experience: Option<PathBuf>,
        #[arg(long)]
        client: Option<PathBuf>,
        #[arg(long)]
        once: bool,
        /// Only refresh files, without a native session
        #[arg(long, conflicts_with = "client")]
        watch_only: bool,
    },
}

#[derive(clap::Subcommand)]
pub enum Config {
    Set {
        #[arg(value_parser=["client"])]
        key: String,
        path: PathBuf,
    },
}
fn launch(path: Option<PathBuf>, dry: bool, wait: bool) -> Result<()> {
    let remember = path.is_some() && !dry;
    let exe = client::manual(path)?;
    let dir = env::current_dir()?;
    let arg = format!(
        "-FormaExperience={}",
        dir.to_str().context("expected Unicode path")?
    );
    println!("Client: {}\nArgument: {arg}", exe.display());
    if !dry {
        let mut cmd = Command::new(&exe);
        cmd.arg(arg);
        let mut child = cmd.spawn()?;
        if remember {
            sdk::set_client(exe)?;
        }
        if wait {
            ensure!(child.wait()?.success(), "client failed");
        }
    }
    Ok(())
}
pub fn run(action: Action, offline: bool) -> Result<ExitCode> {
    match action {
        Action::Clean { dry_run } => recovery::clean(dry_run)?,
        Action::New {
            name,
            namespace: None,
            template,
            kind: None,
            non_interactive: _,
        } if matches!(
            template,
            None | Some(
                Template::Minimal | Template::Webui | Template::Multiplayer | Template::Greybox
            )
        ) =>
        {
            templates::starter(&name, offline, template.unwrap_or(Template::Minimal))?
        }
        Action::New {
            template: Some(Template::Minimal | Template::Multiplayer | Template::Greybox),
            ..
        } => anyhow::bail!("experience templates do not take a namespace"),
        Action::New {
            name,
            non_interactive: _,
            namespace,
            template,
            kind,
        } => templates::create(
            name,
            namespace,
            template.unwrap_or(if kind.as_deref() == Some("bundle") {
                Template::Bundle
            } else {
                Template::Resource
            }),
        )?,
        Action::Sdk(cmd) => sdk::run(cmd, offline)?,
        Action::Client(cmd) => client::run(cmd)?,
        Action::Config {
            action: Config::Set { path, .. },
        } => {
            sdk::set_client(client::manual(Some(path))?)?;
            println!("Saved development client");
        }
        Action::Check { json } => return check::report(json, false),
        Action::Doctor { json } => return check::report(json, true),
        Action::Run {
            experience,
            client,
            dry_run,
        } => {
            if let Some(path) = experience {
                env::set_current_dir(path).context("missing experience directory")?;
            }
            crate::local::development::validate_manifest()?;
            launch(client, dry_run, true)?;
        }
        Action::Dev {
            experience,
            client,
            once,
            watch_only,
        } => {
            if let Some(path) = experience {
                env::set_current_dir(path)?;
            }
            watch::run(once, client, offline, watch_only)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Build only explicitly bound local directories after checking the whole graph.
pub fn build_experience(split: bool) -> Result<()> {
    let _guard = crate::transaction::begin()?;
    let selected = sdk::local_sdk()?;
    let tools = check::Tools::discover();
    let sources = crate::local::development::sources()?;
    ensure!(
        !sources.is_empty(),
        "No local resources. Use forma add with a package directory"
    );
    crate::local::development::inspect(|p| {
        if let Some(sdk) = &selected {
            sdk.check_runtime(p)?;
        }
        tools.validate(p)?;
        Ok(())
    })?;
    crate::local::development::inspect(|project| {
        if sources.contains_key(&project.manifest().package.id) {
            let root = std::path::Path::new(".");
            if split {
                for a in project.build_split(root)? {
                    println!("{a}");
                }
            } else {
                println!("{}", project.build(root)?);
            }
        }
        Ok(())
    })?;
    Ok(())
}
