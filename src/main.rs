use anyhow::Result;
use clap::{Parser, Subcommand};
use forma::local::{self, Edit, Options};
use forma::{archive::Project, developer};
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Forma package tools")]
struct Cli {
    /// Registry URL or official. API commands require an explicit local mock origin
    #[arg(long, global = true)]
    registry: Option<String>,
    /// Use local files and cached registry data only
    #[arg(long, global = true)]
    offline: bool,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Install and supervise dedicated servers
    Server(forma::server::cli::Args),
    /// Manage static registry aliases and package or namespace bindings
    #[command(subcommand)]
    Registry(local::bindings::RegistryCommand),
    /// Read or edit package.version locally (patch, minor, major or exact SemVer)
    Version {
        change: Option<String>,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    #[command(flatten)]
    Signing(forma::signing::Command),
    /// Local Forma API authentication, organizations and private package access
    Api {
        #[command(subcommand)]
        action: forma::identity::api::Action,
    },
    #[command(flatten)]
    Governance(forma::governance::Command),
    /// Build a GitHub release and submit a registry pull request
    Publish(forma::identity::publish::Args),
    #[command(flatten)]
    Identity(forma::identity::Command),
    #[command(flatten)]
    Developer(developer::Action),
    /// Restore damaged resources using the existing lock, retaining backups
    Repair {
        #[arg(long)]
        dry_run: bool,
    },
    /// Create an experience in the current directory
    Init,
    /// Add a project, .forma file or configured package ID[@requirement]
    Add {
        package: String,
        /// Independently trusted SHA-256 required for an unlisted archive URL
        #[arg(long)]
        sha256: Option<String>,
    },
    /// Remove a direct requirement and prune unused packages
    Remove { id: String },
    #[command(flatten)]
    Discovery(forma::registry::Discovery),
    /// Manage the shared package cache
    Cache {
        #[command(subcommand)]
        action: forma::cache::Action,
    },
    /// Compare installed, compatible and latest stable versions
    Outdated,
    /// Update compatible pins, optionally targeting one package
    Update {
        id: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Resolve and install packages
    Install {
        #[arg(long)]
        locked: bool,
        /// Combine --locked and --offline
        #[arg(long)]
        frozen: bool,
    },
    /// Print the installed dependency graph from forma.lock
    Tree,
    /// Check the manifest and selected files
    Validate {
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Write a reproducible archive and checksum to dist
    Build {
        /// Also build provisional client and server artifacts
        #[arg(long)]
        split: bool,
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Validate a local archive and list its contents
    Inspect { archive: PathBuf },
}

fn main() -> Result<std::process::ExitCode> {
    let cli = Cli::parse();
    let opts = Options {
        registry: cli.registry,
        offline: cli.offline,
        ..Options::default()
    };
    match cli.command {
        Command::Server(args) => return Ok(forma::server::cli::run(args)),
        Command::Registry(action) => local::bindings::manage(action)?,
        Command::Version { change, path } => forma::version::run(&path, change)?,
        Command::Signing(cmd) => cmd.run()?,
        Command::Api { action } => forma::identity::api::run(action, opts.registry, opts.offline)?,
        Command::Governance(cmd) => cmd.run(opts.registry, opts.offline)?,
        Command::Publish(args) => {
            return forma::identity::publish::run(args, opts.registry, opts.offline);
        }
        Command::Identity(cmd) => forma::identity::run(cmd, opts.registry, opts.offline)?,
        Command::Init => local::init(opts.registry.as_deref())?,
        Command::Add { package, sha256 } => {
            let edit = if let Some(hash) = sha256 {
                Edit::Unlisted(package, hash)
            } else {
                anyhow::ensure!(
                    !package.contains("://"),
                    "unlisted URLs require --sha256 from an independent trusted source"
                );
                Edit::Add(package)
            };
            local::apply(Some(edit), opts)?;
        }
        Command::Remove { id } => local::apply(Some(Edit::Remove(id)), opts)?,
        Command::Install { locked, frozen } => local::apply(
            None,
            Options {
                locked: locked || frozen,
                offline: opts.offline || frozen,
                ..opts
            },
        )?,
        Command::Discovery(cmd) => forma::registry::discover(cmd, opts.registry, opts.offline)?,
        Command::Cache { action } => forma::cache::run(action)?,
        Command::Outdated => local::apply(
            None,
            Options {
                update: true,
                outdated: true,
                ..opts
            },
        )?,
        Command::Update { id, dry_run } => local::apply(
            None,
            Options {
                update: true,
                target: id,
                dry_run,
                ..opts
            },
        )?,
        Command::Tree => forma::local::tree()?,
        Command::Developer(cmd) => return developer::run(cmd, opts.offline),
        Command::Repair { dry_run } => local::apply(
            None,
            Options {
                locked: true,
                repair: true,
                dry_run,
                ..opts
            },
        )?,
        Command::Validate { path } => {
            println!("Valid {}", Project::load(&path)?.manifest().package.id)
        }
        Command::Build { path, split } => {
            if !path.join("package.toml").exists()
                && (path.join("experience.toml").exists() || path.join("forma.toml").exists())
            {
                std::env::set_current_dir(&path)?;
                developer::build_experience(split)?;
                return Ok(std::process::ExitCode::SUCCESS);
            }
            let project = Project::load(&path)?;
            if split {
                for result in project.build_split(&path)? {
                    println!("{result}");
                }
            } else {
                println!("{}", project.build(&path)?);
            }
        }
        Command::Inspect { archive } => {
            let project = Project::inspect(&archive)?;
            let p = &project.manifest().package;
            println!("{}@{} ({})", p.id, p.version, p.kind);
            println!(
                "Role {}",
                project
                    .manifest()
                    .artifact_role
                    .as_deref()
                    .unwrap_or("full")
            );
            for name in project.names() {
                println!("{name}");
            }
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}
