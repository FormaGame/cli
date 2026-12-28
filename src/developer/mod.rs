mod check;
mod sdk;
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
    /// Create a ready-to-run starter or choose a package template
    New {
        name: String,
        /// Fail instead of prompting to install a missing SDK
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
fn client(path: Option<PathBuf>) -> Result<PathBuf> {
    let raw = if let Some(raw) = path {
        raw
    } else if let Some(saved) = sdk::configured_client()? {
        saved
    } else if let Some(raw) = env::var_os("FORMA_CLIENT") {
        PathBuf::from(raw)
    } else {
        let known = if cfg!(windows) {
            vec![
                PathBuf::from(r"C:\Program Files\Forma\Forma.exe"),
                PathBuf::from(r"C:\Program Files\Forma\Forma\Binaries\Win64\Forma.exe"),
            ]
        } else if cfg!(target_os = "macos") {
            vec![PathBuf::from(
                "/Applications/Forma.app/Contents/MacOS/Forma",
            )]
        } else {
            vec![PathBuf::from("/opt/forma/Forma")]
        };
        let cwd = env::current_dir()?.canonicalize()?;
        known
            .into_iter()
            .find(|p| p.is_file() && p.canonicalize().is_ok_and(|full| !full.starts_with(&cwd)))
            .context(
                "No development client found. Run forma config set client <absolute-executable>",
            )?
    };
    ensure!(raw.is_absolute(), "provide an absolute client path");
    let path = raw.canonicalize().context("client executable missing")?;
    ensure!(path.is_file(), "expected client executable");
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    #[cfg(windows)]
    ensure!(ext == "exe", "expected Windows .exe");
    #[cfg(unix)]
    {
        use std::{io::Read, os::unix::fs::PermissionsExt};
        let mut header = [0u8; 4];
        std::fs::File::open(&path)?
            .read_exact(&mut header)
            .context("invalid client executable")?;
        let script = header.starts_with(b"#!");
        let native = if cfg!(target_os = "macos") {
            matches!(
                u32::from_be_bytes(header),
                0xfeedfacf | 0xcffaedfe | 0xcafebabe | 0xcafebabf
            )
        } else {
            &header == b"\x7fELF"
        };
        ensure!(
            native || script,
            "client executable is for a different platform"
        );
        ensure!(
            ext != "exe" && path.metadata()?.permissions().mode() & 0o111 != 0,
            "expected native executable"
        );
    }
    Ok(path)
}

fn launch(path: Option<PathBuf>, dry: bool, wait: bool) -> Result<()> {
    let remember = path.is_some() && !dry;
    let exe = client(path)?;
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
        Action::New {
            name,
            namespace: None,
            template: None,
            kind: None,
            non_interactive,
        } => templates::starter(&name, offline, non_interactive)?,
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
        Action::Config {
            action: Config::Set { path, .. },
        } => {
            sdk::set_client(client(Some(path))?)?;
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
        } => {
            if let Some(path) = experience {
                env::set_current_dir(path)?;
            }
            watch::run(once, client)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
