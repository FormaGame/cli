use crate::{cache, registry};
use anyhow::{Context, Result, ensure};
use keyring::{Entry, Error};
use zeroize::Zeroizing;

pub(super) type Token = Zeroizing<String>;

pub(super) trait CredentialStore {
    fn read(&self, scope: &str) -> Result<Option<Token>>;
    fn save(&self, scope: &str, token: &str) -> Result<()>;
    fn clear(&self, scope: &str) -> Result<()>;
}

pub(super) struct SystemStore(pub &'static str);
fn entry(service: &str, scope: &str) -> Result<Entry> {
    ensure!(
        cfg!(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        )),
        "OS credential storage unavailable on this platform"
    );
    Entry::new(service, &cache::digest(scope.as_bytes()))
        .map_err(|_| anyhow::anyhow!("cannot open OS credential store"))
}
impl CredentialStore for SystemStore {
    fn read(&self, scope: &str) -> Result<Option<Token>> {
        match entry(self.0, scope)?.get_password() {
            Ok(secret) => Ok(Some(Token::new(secret))),
            Err(Error::NoEntry) => Ok(None),
            Err(_) => anyhow::bail!("cannot read OS credential store"),
        }
    }
    fn save(&self, scope: &str, token: &str) -> Result<()> {
        entry(self.0, scope)?
            .set_password(token)
            .map_err(|_| anyhow::anyhow!("cannot save credential in OS credential store"))
    }
    fn clear(&self, scope: &str) -> Result<()> {
        match entry(self.0, scope)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(_) => anyhow::bail!("cannot remove credential from OS credential store"),
        }
    }
}

pub(super) fn environment(scope: &str) -> Result<Option<Token>> {
    let Some(secret) = std::env::var_os("FORMA_GITHUB_TOKEN") else {
        return Ok(None);
    };
    let target = match std::env::var("FORMA_GITHUB_REGISTRY") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => "official".into(),
        Err(_) => anyhow::bail!("invalid GitHub registry scope"),
    };
    ensure!(
        registry::base(&target)?.as_str() == scope,
        "FORMA_GITHUB_TOKEN is scoped to a different registry"
    );
    let token = secret
        .into_string()
        .ok()
        .context("invalid GitHub credential")?;
    Ok(Some(Token::new(token)))
}
