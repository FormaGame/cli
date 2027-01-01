use super::*;
use clap::Subcommand;
use std::{
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(clap::Args)]
pub struct Args {
    /// Select a registered profile instead of the nearest server.toml
    #[arg(long, global = true)]
    profile: Option<String>,
    /// Emit one JSON object per result or event
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}
#[derive(clap::Args)]
struct Artifact {
    /// Offline engineering directory with artifact.json, artifact.sig and server.zip
    #[arg(long,requires_all=["public_key","manifest_sha256"])]
    artifact: Option<PathBuf>,
    /// Independently approved Ed25519 installation root (base64)
    #[arg(long, requires = "artifact")]
    public_key: Option<String>,
    /// Independently approved SHA-256 of the exact signed manifest
    #[arg(long, requires = "artifact")]
    manifest_sha256: Option<String>,
}
#[derive(Subcommand)]
enum Command {
    /// Verify or activate an approved server build
    Install(Artifact),
    /// Verify a side-by-side replacement for future launches
    Update {
        #[command(flatten)]
        source: Artifact,
        #[arg(long)]
        check: bool,
    },
    /// Create a private Greybox profile in a new directory
    New {
        name: String,
        #[arg(long, default_value_t = 7777)]
        port: u16,
    },
    /// Validate configuration, policy, content and any active installation
    Validate {
        #[arg(long)]
        require_install: bool,
    },
    /// Start and supervise in the foreground. Ctrl+C requests shutdown
    Start {
        #[arg(long,default_value_t=120,value_parser=clap::value_parser!(u64).range(1..=3600))]
        timeout: u64,
    },
    /// Drain and wait for verified exit
    Stop,
    /// Ask the foreground supervisor to revalidate and relaunch
    Restart,
    /// Query the authenticated native instance
    Status,
    Health,
    Readiness,
    Stats,
    /// List admitted players with their exact connection IDs
    Players,
    /// Remove only the specified player and connection pair
    Kick {
        player: String,
        connection: String,
    },
    /// Ask native to validate a staged or current server.toml by digest
    ValidateConfig {
        sha256: String,
    },
    /// Read structured native events
    Logs {
        #[arg(long)]
        follow: bool,
        #[arg(long, default_value_t = 0)]
        after: u64,
    },
    /// List registered profile names
    List,
    /// Inspect or manage authorized native resources
    #[command(subcommand)]
    Resources(Resources),
}
#[derive(Subcommand)]
enum Resources {
    List,
    Refresh,
    Start { id: String },
    Stop { id: String },
    Restart { id: String },
    Ensure { id: String },
    Reload { id: String },
}
impl Resources {
    fn op(self) -> Operation {
        match self {
            Self::List => Operation::Resources,
            Self::Refresh => Operation::Refresh,
            Self::Start { id } => Operation::Manage(Action::Start, id),
            Self::Stop { id } => Operation::Manage(Action::Stop, id),
            Self::Restart { id } => Operation::Manage(Action::Restart, id),
            Self::Ensure { id } => Operation::Manage(Action::Ensure, id),
            Self::Reload { id } => Operation::Manage(Action::Reload, id),
        }
    }
}
fn interrupt() -> Result<impl Fn() -> bool> {
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    ctrlc::set_handler(move || signal.store(true, Ordering::SeqCst))?;
    Ok(move || stop.load(Ordering::SeqCst))
}
pub fn run(args: Args) -> ExitCode {
    let json = args.json;
    let mut emit = |mut v: Value| {
        if json {
            v["ok"] = json!(v.get("error").is_none());
            v["schema"] = json!(1);
            println!("{v}")
        } else if let Some(fields) = v.as_object() {
            for (k, val) in fields {
                println!(
                    "{k}  {}",
                    val.as_str().map_or_else(|| val.to_string(), String::from)
                );
            }
        }
    };
    match execute(args, &mut emit) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let message: String = format!("{e:#}")
                .chars()
                .filter(|c| !c.is_control())
                .collect();
            if json {
                let code = e
                    .downcast_ref::<Rejection>()
                    .map(|r| r.code.as_str())
                    .or_else(|| e.downcast_ref::<Failure>().map(|f| f.code()))
                    .unwrap_or("server_error");
                emit(json!({"error":message,"code":code}))
            } else {
                eprintln!("Server error: {message}")
            }
            ExitCode::FAILURE
        }
    }
}
fn execute(args: Args, emit: &mut dyn FnMut(Value)) -> Result<()> {
    let m = Manager::open()?;
    let selected = args.profile.as_deref();
    let check = matches!(args.command, Command::Update { check: true, .. });
    let output = match args.command {
        Command::Install(source) | Command::Update { source, .. } => {
            ensure!(selected.is_none(), "installation is shared. Omit --profile");
            let input = source.artifact.map(|directory| Source {
                directory,
                key: source.public_key.unwrap(),
                digest: source.manifest_sha256.unwrap(),
            });
            let i = m.install(input.as_ref(), check)?;
            json!({"build":i.build,"manifestSha256":i.digest,"activated":input.is_some() && !check,"source":if input.is_some(){"engineering"}else{"installed only"}})
        }
        Command::New { name, port } => {
            ensure!(selected.is_none(), "use new NAME without --profile");
            let p = m.create(&std::env::current_dir()?, &name, port)?;
            json!({"created":p.path(),"next":format!("cd {name} && forma server validate")})
        }
        Command::List => {
            ensure!(selected.is_none(), "omit --profile to list all profiles");
            json!({"profiles":m.list()?})
        }
        cmd => {
            let p = m.profile(selected)?;
            match cmd {
                Command::Validate { require_install } => {
                    let v = p.validate()?;
                    let i = m.active()?;
                    ensure!(
                        !require_install || i.is_some(),
                        "missing server. Run forma server install"
                    );
                    json!({"profile":p.name(),"valid":true,"address":v.address,"order":v.order,"installation":i.map(|i|i.build),"fingerprint":FINGERPRINT})
                }
                Command::Start { timeout } => {
                    return m.supervise(&p, Duration::from_secs(timeout), &interrupt()?, emit);
                }
                Command::Logs { follow, mut after } => {
                    let stop = interrupt()?;
                    let mut reader = m.log_reader(&p, None);
                    let mut delay = 100;
                    let mut outage = None;
                    let pause = |ms| {
                        for _ in 0..ms / 50 {
                            if stop() {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    };
                    loop {
                        if stop() {
                            return Ok(());
                        }
                        let page = match reader.page(
                            after,
                            Instant::now() + Duration::from_secs(30),
                            &stop,
                        ) {
                            Ok(page) => page,
                            Err(e) if e.downcast_ref::<Failure>() == Some(&Failure::Cancelled) => {
                                return Ok(());
                            }
                            Err(e)
                                if follow
                                    && (e.downcast_ref::<Failure>() == Some(&Failure::Busy)
                                        || e.downcast_ref::<Rejection>()
                                            .is_some_and(|r| r.code == "busy")) =>
                            {
                                pause(150);
                                continue;
                            }
                            Err(e)
                                if follow
                                    && e.downcast_ref::<Failure>()
                                        == Some(&Failure::Unavailable)
                                    && outage.get_or_insert_with(Instant::now).elapsed()
                                        < Duration::from_secs(2) =>
                            {
                                pause(250);
                                continue;
                            }
                            Err(e) => return Err(e),
                        };
                        outage = None;
                        let records = page["records"].as_array().unwrap();
                        if let Some(row) = records.last() {
                            after = row["sequence"].as_u64().unwrap();
                        }
                        delay = if records.is_empty() {
                            (delay * 2).min(800)
                        } else {
                            100
                        };
                        if !records.is_empty() || page["dropped"] != 0 || !follow {
                            emit(page);
                        }
                        if !follow || stop() {
                            return Ok(());
                        }
                        pause(delay);
                    }
                }
                Command::Health => m.request(&p, Operation::Health)?,
                Command::Readiness => m.request(&p, Operation::Readiness)?,
                Command::Stats => m.request(&p, Operation::Stats)?,
                Command::Players => m.request(&p, Operation::Players)?,
                Command::Kick { player, connection } => {
                    m.request(&p, Operation::Kick(player, connection))?
                }
                Command::ValidateConfig { sha256 } => {
                    let report = m.request(&p, Operation::Validate(sha256))?;
                    ensure!(
                        report["valid"] == true,
                        "native configuration issues {}",
                        report["issues"]
                    );
                    report
                }
                Command::Status => m.request(&p, Operation::Status)?,
                Command::Stop => m.request(&p, Operation::Shutdown)?,
                Command::Restart => m.request(&p, Operation::Restart)?,
                Command::Resources(action) => m.request(&p, action.op())?,
                _ => unreachable!(),
            }
        }
    };
    emit(output);
    Ok(())
}
