use super::manifest::{self, Channel, MAX};
use anyhow::{Context, Result, anyhow, bail, ensure};
use semver::Version;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::{Read, Seek},
    time::Duration,
};
use url::Url;

const API: &str = "https://api.github.com/repos/FormaGame/sdk";
pub struct Response {
    pub body: Vec<u8>,
    pub link: String,
}
pub trait Transport {
    fn get(&self, url: &str, limit: u64, asset: bool) -> Result<Response>;
}
pub struct Github(ureq::Agent);
impl Default for Github {
    fn default() -> Self {
        Self(
            ureq::AgentBuilder::new()
                .redirects(0)
                .try_proxy_from_env(false)
                .timeout_connect(Duration::from_secs(8))
                .timeout(Duration::from_secs(40))
                .user_agent(concat!(
                    "Forma-CLI/",
                    env!("CARGO_PKG_VERSION"),
                    " (SDK installer)"
                ))
                .build(),
        )
    }
}
fn approved(u: &Url) -> bool {
    let host = u.host_str().unwrap_or("");
    u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && u.password().is_none()
        && u.fragment().is_none()
        && (matches!(host, "github.com" | "api.github.com")
            || host.ends_with(".githubusercontent.com"))
}
fn bounded(reader: impl Read, limit: u64, length: Option<u64>, asset: bool) -> Result<Vec<u8>> {
    ensure!(
        length.is_none_or(|n| n <= limit),
        "GitHub response exceeds limit"
    );
    let mut data = Vec::new();
    let mut input = reader.take(limit + 1);
    if asset {
        let mut file = tempfile::tempfile()?;
        let n = std::io::copy(&mut input, &mut file)?;
        ensure!(n <= limit, "oversized SDK download");
        file.rewind()?;
        file.read_to_end(&mut data)?;
    } else {
        input.read_to_end(&mut data)?;
    }
    ensure!(data.len() as u64 <= limit, "oversized GitHub response");
    ensure!(
        length.is_none_or(|n| n == data.len() as u64),
        "interrupted SDK download"
    );
    Ok(data)
}
impl Transport for Github {
    fn get(&self, url: &str, limit: u64, asset: bool) -> Result<Response> {
        transfer(url, limit, asset, |u, accept| {
            self.0
                .get(u.as_str())
                .set("Accept", accept)
                .set("Accept-Encoding", "identity")
                .call()
                .map_err(|e| match e {
                    ureq::Error::Status(code, _) => Some(code),
                    _ => None,
                })
        })
    }
}
fn transfer(
    url: &str,
    limit: u64,
    asset: bool,
    mut request: impl FnMut(&Url, &str) -> Result<ureq::Response, Option<u16>>,
) -> Result<Response> {
    let mut u = Url::parse(url)?;
    let mut redirects = 0;
    let mut retries = 0;
    loop {
        ensure!(approved(&u), "unapproved GitHub redirect");
        let accept = if asset {
            "application/octet-stream"
        } else {
            "application/vnd.github+json"
        };
        let result = request(&u, accept);
        let response = match result {
            Ok(r) => r,
            Err(Some(status)) if !matches!(status, 408 | 500 | 502 | 503 | 504) => {
                return Err(status_error(status));
            }
            Err(_) if retries < 2 => {
                backoff(&mut retries);
                continue;
            }
            Err(Some(status)) => return Err(status_error(status)),
            Err(_) => bail!(
                "GitHub connection failed or timed out. Check network access or use --offline"
            ),
        };
        if asset && matches!(response.status(), 301 | 302 | 303 | 307 | 308) {
            ensure!(redirects < 5, "too many SDK redirects");
            redirects += 1;
            u = u
                .join(
                    response
                        .header("Location")
                        .context("missing redirect location")?,
                )
                .context("invalid SDK redirect")?;
            continue;
        }
        ensure!(
            response.status() == 200,
            "unexpected GitHub response {}",
            response.status()
        );
        ensure!(
            response
                .header("Content-Encoding")
                .is_none_or(|v| v == "identity"),
            "unexpected response encoding"
        );
        ensure!(
            response.all("Content-Length").len() <= 1,
            "ambiguous GitHub response length"
        );
        let length = response
            .header("Content-Length")
            .map(str::parse)
            .transpose()?;
        if asset {
            ensure!(
                length.is_none_or(|n| n == limit),
                "incorrect GitHub asset length"
            );
        }
        let link = response.all("Link").join(",");
        match bounded(
            response.into_reader(),
            limit,
            if asset { Some(limit) } else { length },
            asset,
        ) {
            Ok(body) => return Ok(Response { body, link }),
            Err(e)
                if retries < 2
                    && (e.is::<std::io::Error>()
                        || e.to_string() == "interrupted SDK download") =>
            {
                backoff(&mut retries)
            }
            Err(e) => return Err(e.context("SDK transfer failed")),
        }
    }
}
fn backoff(retries: &mut u8) {
    *retries += 1;
    std::thread::sleep(Duration::from_millis(200 * u64::from(*retries)))
}
fn status_error(code: u16) -> anyhow::Error {
    match code {
        401 => anyhow!("GitHub authentication failed for public SDK"),
        403 | 429 => anyhow!("GitHub rate limit or access denied. Retry later or use --offline"),
        404 => anyhow!("GitHub SDK release, tag or asset missing"),
        _ => anyhow!("GitHub SDK server returned HTTP {code}"),
    }
}
fn next(link: &str) -> Result<Option<String>> {
    let mut next = None;
    for part in link.split(',').filter(|p| !p.trim().is_empty()) {
        let (url, attrs) = part
            .trim()
            .split_once('>')
            .context("malformed GitHub Link")?;
        let rel = attrs
            .split(';')
            .find_map(|s| s.trim().strip_prefix("rel="))
            .context("missing pagination relation")?;
        if !rel
            .trim_matches('"')
            .split_whitespace()
            .any(|s| s == "next")
        {
            continue;
        }
        let u = Url::parse(url.strip_prefix('<').context("invalid pagination")?)?;
        ensure!(
            next.is_none()
                && approved(&u)
                && u.host_str() == Some("api.github.com")
                && u.path() == "/repos/FormaGame/sdk/releases",
            "unexpected GitHub pagination destination"
        );
        next = Some(u.to_string());
    }
    Ok(next)
}
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    state: String,
    size: u64,
}
pub struct Assets(BTreeMap<String, Asset>);
impl Assets {
    pub fn size(&self, name: &str) -> Result<u64> {
        Ok(self.0.get(name).context("missing SDK asset")?.size)
    }
    pub fn fetch(&self, http: &dyn Transport, name: &str) -> Result<Vec<u8>> {
        let a = self.0.get(name).context("missing release asset")?;
        let bytes = http
            .get(&format!("{API}/releases/assets/{}", a.id), a.size, true)
            .with_context(|| format!("downloading {name}"))?
            .body;
        ensure!(bytes.len() as u64 == a.size, "incomplete {name} download");
        Ok(bytes)
    }
}
pub fn commit(http: &dyn Transport, version: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Commit {
        sha: String,
    }
    let r = http.get(&format!("{API}/commits/v{version}"), MAX, false)?;
    Ok(serde_json::from_slice::<Commit>(&r.body)?.sha)
}
pub fn discover(
    http: &dyn Transport,
    channel: Channel,
    exact: Option<&str>,
) -> Result<BTreeMap<Version, Assets>> {
    let mut url = format!("{API}/releases?per_page=100");
    let mut found = BTreeMap::new();
    for _ in 0..100 {
        let response = http.get(&url, MAX, false)?;
        let page: Vec<Release> =
            serde_json::from_slice(&response.body).context("invalid SDK release page")?;
        ensure!(page.len() <= 100, "unexpected SDK release count");
        for r in page {
            if r.draft {
                continue;
            }
            let Some(s) = r.tag_name.strip_prefix('v') else {
                continue;
            };
            let Ok((version, line)) = manifest::release(s) else {
                continue;
            };
            if line != channel || exact.is_some_and(|v| v != s) {
                continue;
            }
            ensure!(
                r.prerelease == (channel == Channel::Candidate),
                "incorrect prerelease flag for v{s}"
            );
            let archive = format!("forma-sdk-{s}.zip");
            let mut assets = BTreeMap::new();
            let mut ids = std::collections::HashSet::new();
            for a in r.assets {
                let limit = match a.name.as_str() {
                    "manifest.sig" | "checksums.sha256" => 1024,
                    "manifest.json" => 16384,
                    n if n == archive => MAX,
                    _ => bail!("unexpected SDK asset in v{s}"),
                };
                ensure!(
                    a.id > 0
                        && ids.insert(a.id)
                        && a.state == "uploaded"
                        && (1..=limit).contains(&a.size)
                        && assets.insert(a.name.clone(), a).is_none(),
                    "duplicate or incomplete SDK asset in v{s}"
                );
            }
            ensure!(assets.len() == 4, "missing SDK assets in v{s}");
            ensure!(
                found.insert(version, Assets(assets)).is_none(),
                "duplicate SDK release"
            );
        }
        match next(&response.link)? {
            Some(n) => url = n,
            None => return Ok(found),
        }
    }
    bail!("SDK release discovery truncated after 100 pages")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn destinations_transfers_and_diagnostics() {
        for url in [
            "http://github.com/a",
            "https://token@github.com/a?secret",
            "https://githubusercontent.com.example.net",
            "https://github.com:9000",
        ] {
            assert!(!approved(&Url::parse(url).unwrap()));
        }
        assert!(approved(
            &Url::parse("https://release-assets.githubusercontent.com/a?sig=test").unwrap()
        ));
        assert!(next("<https://api.github.com/repos/other/sdk/releases>; rel=\"next\"").is_err());
        assert!(bounded(&b"a"[..], 10, Some(2), true).is_err());
        assert!(bounded(&b"abc"[..], 2, None, true).is_err());
        assert!(status_error(429).to_string().contains("rate limit"));
        assert!(status_error(401).to_string().contains("authentication"));
        let error = Github::default()
            .get("https://secret@github.com/a?secret", 30, false)
            .err()
            .unwrap();
        assert!(!format!("{error:#}").contains("secret"));
    }
    #[test]
    fn redirect_budget_and_retry() {
        let mut calls = 0;
        let redirected = transfer(API, 2, true, |u, accept| {
            calls += 1;
            assert_eq!(accept, "application/octet-stream");
            match calls {
                1 => Err(Some(503)),
                2 => Ok(concat!("HTTP/1.1 302 Found\r\n",
                                "Location: https://release-assets.githubusercontent.com/file?sig=private\r\n\r\n")
                        .parse().unwrap()),
                _ => {
                    assert_eq!(u.host_str(), Some("release-assets.githubusercontent.com"));
                    Ok(ureq::Response::new(200, "OK", "ok").unwrap())
                }
            }
        }).unwrap();
        assert_eq!(redirected.body, b"ok");
        assert_eq!(calls, 3);
        let mut hops = 0;
        let failure = transfer(API, 2, true, |_, _| {
            hops += 1;
            Ok(
                "HTTP/1.1 302 Found\r\nLocation: https://github.com/asset?secret\r\n\r\n"
                    .parse()
                    .unwrap(),
            )
        })
        .err()
        .unwrap();
        assert_eq!(hops, 6);
        assert!(!format!("{failure:#}").contains("secret"));
    }
    struct Pages(serde_json::Value);
    impl Transport for Pages {
        fn get(&self, url: &str, limit: u64, asset: bool) -> Result<Response> {
            assert!(!asset && limit == MAX);
            let last = url.ends_with("&page=2");
            let body = if last {
                json!([self.0])
            } else {
                json!([{"draft":true,"tag_name":"v0.1.3","prerelease":false,"assets":[]}])
            };
            Ok(Response {
                body: serde_json::to_vec(&body)?,
                link: if last {
                    String::new()
                } else {
                    format!("<{API}/releases?per_page=100&page=2>; rel=\"next\"")
                },
            })
        }
    }
    #[test]
    fn pagination_and_release_metadata() {
        let mut p =
            Pages(json!({"draft":false,"tag_name":"v0.1.2","prerelease":false,"assets":[]}));
        let find = |p: &Pages| discover(p, Channel::Stable, None);
        assert!(find(&p).is_err());
        for (i, name) in [
            "manifest.json",
            "manifest.sig",
            "checksums.sha256",
            "forma-sdk-0.1.2.zip",
        ]
        .iter()
        .enumerate()
        {
            p.0["assets"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":i+1,"name":name,"state":"uploaded","size":10}));
        }
        assert_eq!(find(&p).unwrap().len(), 1);
        p.0["prerelease"] = json!(true);
        assert!(find(&p).is_err());
        p.0["prerelease"] = json!(false);
        p.0["assets"][0]["name"] = json!("manifest.sig");
        assert!(find(&p).is_err());
    }
}
