use super::provisioning::{Bundle, Catalog, Create};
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
#[derive(clap::Args)]
struct RecipeArgs {
    #[arg(long, default_value = "forma.base")]
    recipe: String,
    /// Root of the reviewed 09I distribution
    #[arg(long)]
    packs: Option<PathBuf>,
    /// JSON object keyed by package, then dotted setting name
    #[arg(long)]
    settings: Option<PathBuf>,
    #[arg(long)]
    preview: bool,
}
impl RecipeArgs {
    fn plan(&self, m: &Manager) -> Result<provisioning::Prepared> {
        let catalog = if let Some(path) = &self.packs {
            Catalog::open(path)?
        } else if let Some(bundle) = m.bundle()? {
            bundle.catalog()?
        } else {
            Catalog::open(
                &std::env::current_exe()?
                    .parent()
                    .context("missing program directory")?
                    .join("packs"),
            )?
        };
        let settings = match &self.settings {
            Some(path) => object(&data(path, 1 << 20)?)?,
            None => json!({}),
        };
        catalog.prepare(&self.recipe, &settings)
    }
}
#[derive(Subcommand)]
enum Command {
    /// Create an approved deployment. Defaults to the official Base recipe.
    Create {
        name: String,
        #[arg(long, default_value_t = 7777)]
        port: u16,
        #[command(flatten)]
        recipe: RecipeArgs,
        #[command(flatten)]
        source: Artifact,
        /// Prepare a validated offline profile without acquiring a runtime
        #[arg(long, conflicts_with = "artifact")]
        prepare_only: bool,
    },
    /// Register a private external profile in place
    Import {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long)]
        preview: bool,
        #[arg(long)]
        expected: Option<String>,
    },
    /// Explicit offline native migration. Use --none only to attest no history.
    ImportBans {
        name: Option<String>,
        #[arg(long)]
        none: bool,
    },
    /// Register a verified combined engineering distribution
    Bundle {
        directory: PathBuf,
        #[arg(long)]
        inventory_sha256: String,
        #[arg(long)]
        public_key: String,
        #[arg(long)]
        check: bool,
    },
    /// Review or replace the stopped profile's package set and policy
    Deploy {
        #[command(flatten)]
        recipe: RecipeArgs,
        #[arg(long)]
        expected: Option<String>,
    },
    Packages,
    Recover,
    /// Start the verified local Manager in the foreground
    Manage {
        #[arg(long)]
        headless: bool,
        #[arg(long)]
        unattended: bool,
    },
    Doctor,
    /// Change ordinary profile fields without regenerating server.toml
    Edit {
        file: PathBuf,
        #[arg(long)]
        expected: String,
    },
    /// Reselect a previous verified immutable runtime
    Rollback {
        digest: String,
    },
    RemoveUnused {
        digest: String,
    },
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
        /// The authenticated provider owns Manager supervision
        #[arg(long)]
        provider: bool,
        /// Do not open a browser. Manager remains required for managed installs.
        #[arg(long)]
        headless: bool,
        #[arg(long)]
        unattended: bool,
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
    let update = matches!(args.command, Command::Update { .. });
    let check = matches!(args.command, Command::Update { check: true, .. });
    let output = match args.command {
        Command::Install(source) | Command::Update { source, .. } => {
            ensure!(selected.is_none(), "installation is shared. Omit --profile");
            let input = source.artifact.map(|directory| Source {
                directory,
                key: source.public_key.unwrap(),
                digest: source.manifest_sha256.unwrap(),
            });
            let input = match input {
                None if update => m.bundle()?.as_ref().map(Bundle::server).transpose()?,
                other => other,
            };
            let i = m.install(input.as_ref(), check)?;
            json!({"build":i.build,"manifestSha256":i.digest,"activated":input.is_some() && !check,"source":if input.is_some(){"engineering"}else{"installed only"}})
        }
        Command::Bundle {
            directory,
            inventory_sha256,
            public_key,
            check,
        } => {
            let bundle = Bundle {
                root: directory.canonicalize()?,
                inventory_sha256,
                server_public_key: public_key,
            };
            let installed = m.install_bundle(&bundle, check)?;
            json!({"build":installed.build,"activated":!check,"manager":"verified"})
        }
        Command::Create {
            name,
            port,
            recipe,
            source,
            prepare_only,
        } => {
            ensure!(selected.is_none(), "omit --profile");
            schema::slug(&name)?;
            ensure!(port != 0, "invalid port");
            let plan = recipe.plan(&m)?;
            let source = source.artifact.map(|directory| Source {
                directory,
                key: source.public_key.unwrap(),
                digest: source.manifest_sha256.unwrap(),
            });
            let parent = std::env::current_dir()?;
            let request = Create {
                parent: &parent,
                name: &name,
                port,
                plan: &plan,
                source: source.as_ref(),
            };
            if recipe.preview {
                m.preview_creation(&request, prepare_only)?
            } else {
                let cancel = interrupt()?;
                let p = if prepare_only {
                    m.create_prepared(&parent, &name, port, &plan, &cancel, emit)?
                } else {
                    m.provision_server(request, &cancel, emit)?
                };
                json!({"created":p.path(),"recipe":recipe.recipe,"preparedOnly":prepare_only,"profileSha256":deployment::profile_digest(&p)?})
            }
        }
        Command::Import {
            path,
            preview,
            expected,
        } => {
            ensure!(selected.is_none(), "omit --profile");
            let info = m.preview_import(&path)?;
            if preview {
                info
            } else {
                let p = m.import_profile(
                    &path,
                    expected
                        .as_deref()
                        .unwrap_or(info["profileSha256"].as_str().unwrap()),
                )?;
                json!({"registered":p.name(),"path":p.path(),"copied":false})
            }
        }
        Command::ImportBans { name, none } => {
            ensure!(name.is_none() || selected.is_none(), "choose one profile");
            m.import_bans(&m.profile(name.as_deref().or(selected))?, none)?
        }
        Command::Manage { .. } => {
            m.run_manager()?;
            json!({"manager":"stopped"})
        }
        Command::Doctor => {
            let bundle = m.bundle()?;
            if let Some(b) = &bundle {
                b.inspect()?;
            }
            let profile = if selected.is_some()
                || std::env::current_dir()?
                    .ancestors()
                    .any(|p| p.join("server.toml").exists())
            {
                m.profile(selected)?.packages()?
            } else {
                Value::Null
            };
            json!({"fingerprint":FINGERPRINT,"runtime":m.active()?,"manager":if bundle.is_some(){"verified"}else{"unregistered"},"profiles":m.list()?,"profile":profile,"availableBytes":storage(&m.root)?})
        }
        Command::Rollback { digest } => json!({"active":m.activate_installed(&digest)?}),
        Command::RemoveUnused { digest } => {
            m.remove_unused(&digest)?;
            json!({"removed":digest})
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
                Command::Packages => p.packages()?,
                Command::Edit { file, expected } => {
                    json!({"profileSha256":p.edit(&expected,&object(&data(&file,1<<20)?)?)?})
                }
                Command::Recover => {
                    p.recover_deployment()?;
                    json!({"recovered":true})
                }
                Command::Deploy { recipe, expected } => {
                    let plan = recipe.plan(&m)?;
                    if recipe.preview {
                        json!({"plan":plan.preview(),"current":p.packages()?})
                    } else {
                        p.deploy(
                            &expected
                                .context("review --preview and pass --expected PROFILE_SHA256")?,
                            &plan,
                            &interrupt()?,
                            emit,
                        )?
                    }
                }
                Command::Start {
                    timeout,
                    provider,
                    headless: _,
                    unattended: _,
                } => {
                    if !provider && m.bundle()?.is_some() {
                        m.ensure_manager()?;
                    }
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
