use super::{Account, AuthenticationProvider, credentials::Token};
use anyhow::{Context, Result, bail, ensure};
use oauth2::{
    AuthType, ClientId, DeviceAuthorizationUrl, HttpRequest, HttpResponse, Scope,
    StandardDeviceAuthorizationResponse, TokenResponse, TokenUrl, basic::BasicClient,
};
use serde_json::Value;
use std::{
    io::{self, Read},
    time::Duration,
};
use zeroize::Zeroizing;

pub(super) struct Github {
    agent: ureq::Agent,
    api: String,
    oauth: String,
    uploads: String,
    pub(super) raw: String,
}

fn body(response: ureq::Response) -> io::Result<Vec<u8>> {
    let mut bytes = vec![];
    response
        .into_reader()
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 1024 * 1024 {
        return Err(io::Error::other("GitHub response too large"));
    }
    Ok(bytes)
}
impl Github {
    pub fn new() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .redirects(0)
                .try_proxy_from_env(false)
                .timeout(Duration::from_secs(30))
                .user_agent("forma-cli")
                .build(),
            api: "https://api.github.com".into(),
            uploads: "https://uploads.github.com".into(),
            raw: "https://raw.githubusercontent.com/FormaGame/registry".into(),
            oauth: "https://github.com".into(),
        }
    }
    #[cfg(test)]
    pub fn mock(url: &str) -> Self {
        Self {
            api: url.into(),
            uploads: url.into(),
            raw: url.into(),
            oauth: url.into(),
            ..Self::new()
        }
    }

    // GitHub can return OAuth error bodies with HTTP 200. Normalize them
    // for the OAuth library's standard pending and slow_down handling.
    fn oauth_request(&self, req: HttpRequest) -> io::Result<HttpResponse> {
        let result = self
            .agent
            .post(&req.uri().to_string())
            .set("Accept", "application/json")
            .set("Content-Type", "application/x-www-form-urlencoded")
            .send_bytes(req.body());
        let res = match result {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(_) => return Err(io::Error::other("GitHub connection failed")),
        };
        let status = res.status();
        let bytes = body(res)?;
        let error = serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| v.get("error").is_some());
        oauth2::http::Response::builder()
            .status(if error { 400 } else { status })
            .header("Content-Type", "application/json")
            .body(bytes)
            .map_err(io::Error::other)
    }
    pub fn request(
        &self,
        token: &str,
        method: &str,
        path: &str,
        data: Option<Value>,
    ) -> Result<Value> {
        ensure!(
            !token.is_empty() && token.len() <= 4096 && token.bytes().all(|b| b.is_ascii_graphic()),
            "invalid GitHub credential"
        );
        let auth = Zeroizing::new(format!("Bearer {token}"));
        let req = self
            .agent
            .request(method, &format!("{}{path}", self.api))
            .set("Authorization", &auth)
            .set("Accept", "application/vnd.github+json");
        let response = if let Some(data) = data {
            req.set("Content-Type", "application/json")
                .send_string(&data.to_string())
        } else {
            req.call()
        };
        Self::response(response)
    }
    fn response(response: std::result::Result<ureq::Response, ureq::Error>) -> Result<Value> {
        let res = match response {
            Ok(r) if matches!(r.status(), 200 | 201) => r,
            Err(ureq::Error::Status(401, _)) => {
                bail!("GitHub credential expired or revoked. Run forma login again")
            }
            Err(ureq::Error::Status(403, _)) => bail!(
                "GitHub denied access or rate limited this request. Writes require repository permissions"
            ),
            Err(ureq::Error::Status(404, _)) => return Err(crate::transport::NotFound.into()),
            Err(ureq::Error::Status(code, _)) => bail!("GitHub request failed (HTTP {code})"),
            _ => bail!("GitHub unavailable or unexpected redirect"),
        };
        serde_json::from_slice(
            &body(res).map_err(|_| anyhow::anyhow!("cannot read GitHub response"))?,
        )
        .map_err(|_| anyhow::anyhow!("invalid GitHub response"))
    }
    pub fn get(&self, token: &str, path: &str) -> Result<Value> {
        self.request(token, "GET", path, None)
    }

    pub fn optional(&self, token: &str, path: &str) -> Result<Option<Value>> {
        match self.get(token, path) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.is::<crate::transport::NotFound>() => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub fn upload(
        &self,
        token: &str,
        repo: &str,
        release: u64,
        name: &str,
        bytes: &[u8],
    ) -> Result<Value> {
        let mut url = url::Url::parse(&format!(
            "{}/repos/{repo}/releases/{release}/assets",
            self.uploads
        ))?;
        url.query_pairs_mut().append_pair("name", name);
        let auth = Zeroizing::new(format!("Bearer {token}"));
        Self::response(
            self.agent
                .post(url.as_str())
                .timeout(Duration::from_secs(180))
                .set("Authorization", &auth)
                .set("Accept", "application/vnd.github+json")
                .set("Content-Type", "application/octet-stream")
                .send_bytes(bytes),
        )
    }

    pub(super) fn device(
        &self,
        id: String,
        claims: bool,
        sleep: impl Fn(Duration),
    ) -> Result<Token> {
        ensure!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'),
            "invalid OAuth client ID"
        );
        let client = BasicClient::new(ClientId::new(id))
            .set_device_authorization_url(DeviceAuthorizationUrl::new(format!(
                "{}/login/device/code",
                self.oauth
            ))?)
            .set_token_uri(TokenUrl::new(format!(
                "{}/login/oauth/access_token",
                self.oauth
            ))?)
            .set_auth_type(AuthType::RequestBody);
        let http = |req| self.oauth_request(req);
        let mut start = client.exchange_device_code();
        if claims {
            start = start.add_scope(Scope::new("public_repo".into()));
        }
        let details: StandardDeviceAuthorizationResponse = start.request(&http).map_err(|_| {
            anyhow::anyhow!(
                "GitHub device login unavailable. Check the client ID and device flow configuration"
            )
        })?;
        let code = details.user_code().secret();
        ensure!(
            details.verification_uri().as_str() == "https://github.com/login/device"
                && (1..=32).contains(&code.len())
                && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                && (1..=60).contains(&details.interval().as_secs()),
            "unexpected GitHub device challenge"
        );
        eprintln!("Visit https://github.com/login/device and enter {code}");
        let remaining = details
            .expires_in()
            .min(Duration::from_secs(900))
            .saturating_sub(details.interval());
        ensure!(!remaining.is_zero(), "expired GitHub device challenge");
        sleep(details.interval());
        let token = client
            .exchange_device_access_token(&details)
            .request(&http, sleep, Some(remaining))
            .map_err(|_| {
                anyhow::anyhow!(
                    "GitHub login denied, expired or interrupted. Run forma login again"
                )
            })?;
        Ok(Token::new(token.access_token().secret().clone()))
    }
}

impl AuthenticationProvider for Github {
    fn authorize(&self, claims: bool) -> Result<Token> {
        let id = std::env::var("FORMA_GITHUB_CLIENT_ID").context(
            "set FORMA_GITHUB_CLIENT_ID to a GitHub OAuth app ID with device flow enabled",
        )?;
        self.device(id, claims, std::thread::sleep)
    }
    fn account(&self, token: &str) -> Result<Account> {
        let data = self.get(token, "/user")?;
        let id = data["id"]
            .as_u64()
            .filter(|id| *id > 0)
            .context("missing GitHub account ID")?;
        let login = data["login"].as_str().context("missing GitHub login")?;
        ensure!(super::valid_login(login), "invalid GitHub login");
        Ok(Account {
            provider: "github".into(),
            account_id: id.to_string(),
            username: Some(login.to_owned()),
        })
    }
}
