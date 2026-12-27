//! Local-only Forma API prototype. No public registry fallback or shared cache.
mod install;
pub(crate) use install::validate_private_pin;
mod marketplace;
use marketplace::Marketplace;

use super::credentials::{CredentialStore, SystemStore, Token};
use crate::{cache, namespace, package_id, transport};
use anyhow::{Context, Result, bail, ensure};
use clap::{Subcommand, ValueEnum};
use serde::Deserialize;
use std::{
    env,
    io::{self, IsTerminal, Read},
    path::PathBuf,
    time::Duration,
};
use url::Url;

#[derive(Subcommand)]
pub enum Action {
    /// Browse and acquire client packages on the local marketplace
    #[command(subcommand)]
    Marketplace(Marketplace),
    /// Upload an approved signed fixture to the mock object store as its owner
    Upload { archive: PathBuf },
    /// Verify a fixture access token from stdin and save it in the OS credential store
    Login,
    /// Verify the current Forma identity
    Status,
    /// Remove the local credential
    Logout,
    /// Revoke the active token on the mock service
    Revoke,
    /// Manage organization membership on the mock service
    #[command(subcommand)]
    Org(Org),
    /// Search private packages visible to this account
    Search {
        #[arg(default_value = "")]
        query: String,
    },
    /// Inspect private release metadata for one role
    Info {
        id: String,
        #[arg(long, default_value = "client")]
        role: Role,
    },
    /// Install a private dependency graph into a new directory
    Install {
        package: String,
        destination: PathBuf,
        #[arg(long)]
        role: Role,
        #[arg(long)]
        locked: Option<PathBuf>,
    },
}
#[derive(Subcommand)]
pub enum Org {
    List,
    Create {
        name: String,
    },
    Members {
        name: String,
    },
    Invite {
        name: String,
        account: String,
        #[arg(long,default_value="reader", value_parser=["reader","developer"])]
        role: String,
    },
    Accept {
        name: String,
    },
    Remove {
        name: String,
        account: String,
    },
}
#[derive(Clone, Copy, ValueEnum)]
pub enum Role {
    Client,
    Server,
    Full,
}
impl Role {
    fn name(self) -> &'static str {
        match self {
            Self::Client => "client",
            Self::Server => "server",
            Self::Full => "full",
        }
    }
}

pub(super) fn endpoint(raw: &str) -> Result<Url> {
    let url = transport::url(raw)?;
    ensure!(
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some()
            && url.path() == "/",
        "expected explicit loopback mock origin http://127.0.0.1:PORT"
    );
    Ok(url.join("v1/")?)
}

struct Client {
    base: Url,
    token: Token,
    agent: ureq::Agent,
}
#[derive(Deserialize)]
struct Identity {
    account: String,
}

impl Client {
    fn new(base: Url, token: Token) -> Result<Self> {
        ensure!(
            (12..=256).contains(&token.len())
                && token.starts_with("forma_mock_")
                && token
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "expected a synthetic Forma mock token"
        );
        let agent = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .redirects(0)
            .timeout(Duration::from_secs(15))
            .build();
        Ok(Self { base, token, agent })
    }
    fn request(&self, method: &str, path: &str, limit: u64) -> Result<Vec<u8>> {
        self.exchange(method, path, limit, None)
    }
    fn exchange(
        &self,
        method: &str,
        path: &str,
        limit: u64,
        body: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        let url = self.base.join(path)?;
        ensure!(
            url.origin() == self.base.origin() && url.path().starts_with("/v1/"),
            "invalid API route"
        );
        let auth = Token::new(format!("Bearer {}", self.token.as_str()));
        let request = self
            .agent
            .request(method, url.as_str())
            .set("Authorization", &auth)
            .set("Accept-Encoding", "identity");
        let response = match body {
            Some(data) => request
                .set("Content-Type", "application/octet-stream")
                .send_bytes(data),
            None => request.call(),
        };
        let res = match response {
            Ok(r) if r.status() == 200 => r,
            Ok(_) => bail!("unexpected API response or redirect"),
            Err(ureq::Error::Status(401, _)) => bail!("invalid or expired Forma session"),
            Err(ureq::Error::Status(403 | 404, _)) => bail!("unavailable or access denied"),
            Err(ureq::Error::Status(code, _)) => bail!("Forma API error {code}"),
            Err(_) => bail!("Forma API connection failed"),
        };
        let mut data = vec![];
        res.into_reader().take(limit + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 <= limit, "oversized API response");
        Ok(data)
    }
    fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T> {
        serde_json::from_slice(&self.request("GET", path, cache::META)?)
            .map_err(|_| anyhow::anyhow!("invalid API metadata"))
    }
    fn identity(&self) -> Result<String> {
        let user: Identity = self.get("me")?;
        namespace(&user.account)?;
        Ok(user.account)
    }
    fn org(&self, cmd: Org) -> Result<()> {
        let (method, path) = match cmd {
            Org::List => ("GET", "orgs".into()),
            Org::Create { name } => {
                namespace(&name)?;
                ("POST", format!("orgs/{name}"))
            }
            Org::Members { name } => {
                namespace(&name)?;
                ("GET", format!("orgs/{name}/members"))
            }
            Org::Invite {
                name,
                account,
                role,
            } => {
                namespace(&name)?;
                namespace(&account)?;
                ("POST", format!("orgs/{name}/invites/{account}/{role}"))
            }
            Org::Accept { name } => {
                namespace(&name)?;
                ("POST", format!("orgs/{name}/accept"))
            }
            Org::Remove { name, account } => {
                namespace(&name)?;
                namespace(&account)?;
                ("DELETE", format!("orgs/{name}/members/{account}"))
            }
        };
        if method == "GET" {
            let records: std::collections::BTreeMap<String, String> = self.get(&path)?;
            for (name, role) in records {
                namespace(&name)?;
                ensure!(
                    matches!(role.as_str(), "owner" | "reader" | "developer"),
                    "invalid membership"
                );
                println!("{name}  {role}");
            }
        } else {
            self.request(method, &path, 1024)?;
            println!("Organization updated");
        }
        Ok(())
    }
}

pub fn run(action: Action, registry: Option<String>, offline: bool) -> Result<()> {
    let base = endpoint(&registry.context("specify the local API origin with --registry")?)?;
    let store = SystemStore("dev.formagame.cli.forma");
    if matches!(action, Action::Logout) {
        store.clear(base.as_str())?;
        println!("Local Forma credential removed. Environment overrides are unchanged.");
        return Ok(());
    }
    ensure!(
        !offline,
        "private packages require online authorization from the mock API"
    );
    if matches!(action, Action::Login) {
        ensure!(
            !io::stdin().is_terminal(),
            "pipe a mock access token on stdin"
        );
        let mut token = Token::new(String::new());
        io::stdin().take(259).read_to_string(&mut token)?;
        ensure!(token.len() <= 258, "invalid credential length");
        return login(base, token, &store);
    }
    let from_env = env::var_os("FORMA_API_TOKEN").is_some();
    let token = if from_env {
        ensure!(
            endpoint(
                &env::var("FORMA_API_ORIGIN").context("set FORMA_API_ORIGIN for the mock token")?
            )? == base,
            "Forma token scoped to another origin"
        );
        Token::new(
            env::var("FORMA_API_TOKEN")
                .ok()
                .context("invalid token encoding")?,
        )
    } else {
        store.read(base.as_str())?.context("run forma api login")?
    };
    let client = Client::new(base, token)?;
    match action {
        Action::Login | Action::Logout => unreachable!(),
        Action::Status => println!("Forma account {}", client.identity()?),
        Action::Revoke => {
            client.request("POST", "revoke", 1024)?;
            if !from_env {
                store.clear(client.base.as_str())?;
            }
            println!("Session revoked");
        }
        Action::Marketplace(cmd) => client.marketplace(cmd)?,
        Action::Upload { archive } => client.upload(&archive)?,
        Action::Org(cmd) => client.org(cmd)?,
        Action::Search { query } => {
            for id in client.get::<Vec<String>>("packages")? {
                package_id(&id)?;
                if id.contains(&query) {
                    println!("{id}");
                }
            }
        }
        Action::Info { id, role } => client.info(&id, role)?,
        Action::Install {
            package,
            destination,
            role,
            locked,
        } => client.install(&package, &destination, role, locked.as_deref(), None)?,
    }
    Ok(())
}
pub(super) fn login(base: Url, token: Token, store: &dyn CredentialStore) -> Result<()> {
    let client = Client::new(
        base,
        Token::new(token.trim_end_matches(['\r', '\n']).into()),
    )?;
    let account = client.identity()?;
    store.save(client.base.as_str(), &client.token)?;
    println!("Signed in as {account}");
    Ok(())
}
