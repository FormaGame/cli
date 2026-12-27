use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Read,
    net::{IpAddr, ToSocketAddrs},
    time::Duration,
};
use url::Url;

pub fn url(raw: &str) -> Result<Url> {
    ensure!(
        !raw.chars().any(|c| c.is_control() || c.is_whitespace()),
        "invalid URL"
    );
    let (_, tail) = raw.split_once("://").context("expected absolute URL")?;
    let authority = tail.split(['/', '?', '#']).next().unwrap_or_default();
    ensure!(
        !authority.is_empty()
            && !authority.contains('@')
            && !authority.ends_with(':')
            && !raw.contains('\\'),
        "invalid URL authority"
    );
    let url = Url::parse(raw).context("invalid registry or artifact URL")?;
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.host().is_some()
            && (url.scheme() == "https" || local(&url)),
        "expected HTTPS URL without credentials, query or fragment (HTTP only on loopback)"
    );
    Ok(url)
}

fn local(url: &Url) -> bool {
    url.scheme() == "http" && matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))
}

#[derive(Debug)]
pub(crate) struct NotFound;
impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP 404")
    }
}
impl std::error::Error for NotFound {}

pub struct Http {
    agent: ureq::Agent,
    base: Url,
}

impl Http {
    pub fn new(base: Url) -> Self {
        let mock = local(&base);
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .try_proxy_from_env(false)
            .timeout(Duration::from_secs(30))
            .timeout_connect(Duration::from_secs(8))
            .resolver(move |host: &str| {
                Ok(host
                    .to_socket_addrs()?
                    .filter(|addr| {
                        let ip = addr.ip().to_canonical();
                        if mock {
                            return ip.is_loopback();
                        }
                        if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
                            return false;
                        }
                        match ip {
                            IpAddr::V4(v) => {
                                !v.is_private()
                                    && !v.is_link_local()
                                    && !v.is_broadcast()
                                    && v.octets()[0] != 0
                                    && !(v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]))
                            }
                            IpAddr::V6(v) => v.segments()[0] & 0xe000 == 0x2000,
                        }
                    })
                    .collect())
            })
            .build();
        Self { agent, base }
    }

    pub fn validate(&self, url: &Url) -> Result<()> {
        ensure!(
            if local(&self.base) {
                url.origin() == self.base.origin()
            } else {
                url.scheme() == "https"
            },
            "untrusted artifact or redirect origin"
        );
        Ok(())
    }

    pub fn get(&self, mut target: Url, limit: u64, artifact: bool) -> Result<Vec<u8>> {
        for _ in 0..=4 {
            self.validate(&target)?;
            let res = match self.agent.get(target.as_str()).call() {
                Ok(r) => r,
                Err(ureq::Error::Status(404, _)) => return Err(NotFound.into()),
                Err(ureq::Error::Status(code, _)) => bail!("HTTP {code}"),
                Err(_) => bail!("connection failed or timed out"),
            };
            if artifact && matches!(res.status(), 301 | 302 | 303 | 307 | 308) {
                let next = target.join(res.header("Location").context("missing redirect URL")?)?;
                ensure!(
                    next.username().is_empty()
                        && next.password().is_none()
                        && next.fragment().is_none(),
                    "invalid redirect"
                );
                target = next;
                continue;
            }
            ensure!(
                res.status() == 200,
                "unexpected HTTP status {}",
                res.status()
            );
            if let Some(size) = res.header("Content-Length") {
                ensure!(
                    size.parse::<u64>()? <= limit,
                    "HTTP response exceeds size limit"
                );
            }
            let mut data = Vec::new();
            res.into_reader()
                .take(limit + 1)
                .read_to_end(&mut data)
                .map_err(|_| anyhow::anyhow!("incomplete HTTP response"))?;
            ensure!(
                data.len() as u64 <= limit,
                "HTTP response exceeds size limit"
            );
            return Ok(data);
        }
        bail!("too many redirects")
    }
}
