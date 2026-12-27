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
    /// Create a resource, bundle or development experience
    New {
        name: String,
        #[arg(long)]
        namespace: Option<String>,
        #[arg(long="type",alias="kind",value_parser=["resource","bundle"],conflicts_with="template")]
        kind: Option<String>,
        #[arg(long, value_enum)]
        template: Option<Template>,
    },
    /// Manage local Lua SDK checkouts
    #[command(subcommand)]
    Sdk(sdk::Action),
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
    /// Watch local directory sources and refresh verified installations
    Dev {
        #[arg(long)]
        experience: Option<PathBuf>,
        #[arg(long)]
        client: Option<PathBuf>,
        #[arg(long)]
        once: bool,
    },
}

fn client(path: Option<PathBuf>) -> Result<PathBuf> {
    let raw = path
        .or_else(|| env::var_os("FORMA_CLIENT").map(PathBuf::from))
        .context("set FORMA_CLIENT or pass --client")?;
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
    let exe = client(path)?;
    let dir = env::current_dir()?;
    let arg = format!(
        "-FormaExperience={}",
        dir.to_str().context("expected Unicode path")?
    );
    println!("Client: {}\nArgument: {arg}", exe.display());
    if !dry {
        let mut cmd = Command::new(exe);
        cmd.arg(arg);
        if wait {
            ensure!(cmd.status()?.success(), "client failed");
        } else {
            cmd.spawn()?;
        }
    }
    Ok(())
}
pub fn run(action: Action) -> Result<ExitCode> {
    match action {
        Action::New {
            name,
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
        Action::Sdk(cmd) => sdk::run(cmd)?,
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
