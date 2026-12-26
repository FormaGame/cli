pub mod api;
mod credentials;
mod github;
pub(crate) mod namespace;
pub mod publish;
use crate::registry::{self, Registry};
use anyhow::{Context, Result, ensure};
use credentials::{CredentialStore, SystemStore, Token};
use github::Github;
use serde::{Deserialize, Serialize};
#[cfg(test)]
mod tests;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Account {
    provider: String,
    account_id: String,
    username: Option<String>,
}
fn valid_login(login: &str) -> bool {
    (1..=39).contains(&login.len())
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
impl Account {
    pub(crate) fn github(id: std::num::NonZeroU64) -> Self {
        Self {
            provider: "github".into(),
            account_id: id.to_string(),
            username: None,
        }
    }
    pub(crate) fn id(&self) -> &str {
        &self.account_id
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        self.provider == other.provider && self.account_id == other.account_id
    }
    fn label(&self) -> String {
        format!(
            "{} ({}:{})",
            self.username.as_deref().unwrap_or("-"),
            self.provider,
            self.account_id
        )
    }
}
trait AuthenticationProvider {
    fn authorize(&self, claims: bool) -> Result<Token>;
    fn account(&self, token: &str) -> Result<Account>;
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Authenticate with GitHub
    Login {
        /// Require a registry-scoped CI token, without prompting or saving
        #[arg(long)]
        non_interactive: bool,
        /// Request public repository access for claims and publication
        #[arg(long, visible_alias = "publish")]
        claims: bool,
    },
    /// Remove the selected registry's stored GitHub credential
    Logout,
    /// Display the current account and its namespaces
    Whoami,
    /// Check the selected credential
    Auth {
        #[command(subcommand)]
        action: Auth,
    },
    /// Read ownership, check publisher access or request a namespace
    Namespace {
        #[command(subcommand)]
        action: Namespace,
    },
}
#[derive(clap::Subcommand)]
pub enum Auth {
    Status,
}
#[derive(clap::Subcommand)]
pub enum Namespace {
    /// Propose a local membership invitation
    Invite {
        namespace: String,
        account: std::num::NonZeroU64,
        #[arg(long, value_enum, default_value = "contributor")]
        role: crate::governance::Role,
        #[command(flatten)]
        context: crate::governance::ContextArgs,
    },
    /// Propose removing a local member
    Remove {
        namespace: String,
        account: std::num::NonZeroU64,
        #[command(flatten)]
        context: crate::governance::ContextArgs,
    },
    /// Propose an independently reviewed local ownership transfer
    Transfer {
        namespace: String,
        account: std::num::NonZeroU64,
        #[command(flatten)]
        context: crate::governance::ContextArgs,
    },
    /// List namespaces associated with the current account
    List,
    /// Show a public ownership record
    #[command(visible_alias = "members")]
    Info { id: String },
    /// Check publisher access to a namespace or package ID
    Permissions { id: String },
    /// Open a namespace claim pull request in the official registry
    Claim {
        id: String,
        #[arg(long)]
        dry_run: bool,
    },
}

fn login(
    provider: &impl AuthenticationProvider,
    store: &impl CredentialStore,
    scope: &str,
    ci: Option<Token>,
    non_interactive: bool,
    claims: bool,
) -> Result<Account> {
    if let Some(token) = ci {
        return provider.account(&token);
    }
    ensure!(
        !non_interactive,
        "missing FORMA_GITHUB_TOKEN for non-interactive login"
    );
    let token = provider.authorize(claims)?;
    let account = provider.account(&token)?;
    store.save(scope, &token)?;
    Ok(account)
}

fn credential(scope: &str, non_interactive: bool) -> Result<Token> {
    if let Some(t) = credentials::environment(scope)? {
        return Ok(t);
    }
    ensure!(
        !non_interactive,
        "missing FORMA_GITHUB_TOKEN for non-interactive operation"
    );
    SystemStore("dev.formagame.cli.github")
        .read(scope)?
        .context("not authenticated. Run forma login")
}

fn publisher_namespace(id: &str) -> Result<&str> {
    if id.contains('.') {
        crate::package_id(id)
    } else {
        crate::namespace(id)?;
        Ok(id)
    }
}

pub fn run(command: Command, raw: Option<String>, offline: bool) -> Result<()> {
    use crate::governance::Change;
    let command = match command {
        Command::Namespace {
            action:
                Namespace::Invite {
                    namespace,
                    account,
                    role,
                    context,
                },
        } => {
            return context.propose(
                Change::Invite {
                    namespace,
                    account,
                    role,
                },
                raw,
            );
        }
        Command::Namespace {
            action:
                Namespace::Remove {
                    namespace,
                    account,
                    context,
                },
        } => return context.propose(Change::Remove { namespace, account }, raw),
        Command::Namespace {
            action:
                Namespace::Transfer {
                    namespace,
                    account,
                    context,
                },
        } => return context.propose(Change::Transfer { namespace, account }, raw),
        other => other,
    };
    let target = match &command {
        Command::Namespace {
            action:
                Namespace::Permissions { id } | Namespace::Info { id } | Namespace::Claim { id, .. },
        } => Some(id.as_str()),
        _ => None,
    };
    let scope = crate::local::bindings::select(raw, target)?;
    let store = SystemStore("dev.formagame.cli.github");
    if matches!(command, Command::Logout) {
        store.clear(&scope)?;
        println!("Stored GitHub credential removed for {scope}");
        if std::env::var_os("FORMA_GITHUB_TOKEN").is_some() {
            eprintln!("Environment credentials remain active until unset");
        }
        return Ok(());
    }
    if let Command::Namespace {
        action: Namespace::Info { id },
    } = &command
    {
        crate::namespace(id)?;
        namespace::lookup(&Registry::open(&scope, offline)?, id)?.show();
        return Ok(());
    }
    ensure!(
        !offline,
        "identity and permission checks require online verification"
    );
    // Reject invalid targets before accessing credentials or contacting GitHub.
    match &command {
        Command::Namespace {
            action: Namespace::Claim { id, dry_run },
        } => {
            crate::namespace(id)?;
            ensure!(
                !matches!(id.as_str(), "forma" | "formagame"),
                "reserved namespace"
            );
            ensure!(
                *dry_run || scope == registry::OFFICIAL,
                "only the official registry supports claim submission"
            );
        }
        Command::Namespace {
            action: Namespace::Permissions { id },
        } => {
            publisher_namespace(id)?;
        }
        _ => (),
    }
    let github = Github::new();

    if let Command::Login {
        non_interactive,
        claims,
    } = command
    {
        ensure!(
            !claims || scope == registry::OFFICIAL,
            "claim submission requires the official registry"
        );
        let ci = credentials::environment(&scope)?;
        let ephemeral = ci.is_some();
        let user = login(&github, &store, &scope, ci, non_interactive, claims)?;
        println!(
            "Authenticated {} for {scope} ({})",
            user.label(),
            if ephemeral {
                "environment"
            } else {
                "OS credential store"
            }
        );
        return Ok(());
    }
    let token = credential(&scope, false)?;
    let user = github.account(&token)?;
    match command {
        Command::Auth { .. } => println!("Authenticated {} for {scope}", user.label()),
        Command::Whoami
        | Command::Namespace {
            action: Namespace::List,
        } => {
            println!("Account: {}\nRegistry: {scope}", user.label());
            namespace::list(&Registry::open(&scope, false)?, &user)?;
        }
        Command::Namespace {
            action: Namespace::Permissions { id },
        } => {
            let owner = publisher_namespace(&id)?;
            let record = namespace::lookup(&Registry::open(&scope, false)?, owner)?;
            println!(
                "{owner}  {}  Publisher permission granted",
                record.permission(&user)?
            );
        }
        Command::Namespace {
            action: Namespace::Claim { id, dry_run },
        } => {
            if dry_run {
                let proposed = namespace::proposal(&Registry::open(&scope, false)?, &id, &user)?;
                println!("Dry run for namespaces/{id}.toml\n{proposed}");
            } else {
                let number = namespace::submit(&github, &token, &user, &id, |sha| {
                    Registry::open(
                        &format!("https://raw.githubusercontent.com/FormaGame/registry/{sha}/"),
                        false,
                    )
                })?;
                println!("Pending review: https://github.com/FormaGame/registry/pull/{number}");
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}
