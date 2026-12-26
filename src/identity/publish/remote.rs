use super::{
    super::{Account, github::Github, namespace},
    plan::{Asset, Plan},
};
use crate::{
    cache::{self, Cache},
    package_id,
    registry::{Registry, RegistryProvider},
    resolver,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

const UPSTREAM: &str = "/repos/FormaGame/registry";
pub(super) struct Session<'a> {
    pub github: &'a Github,
    pub token: &'a str,
    pub user: &'a Account,
    #[cfg(test)]
    pub cache: Option<&'a std::path::Path>,
}
pub(super) struct Snapshot {
    pub revision: String,
    pub repo_id: u64,
    pub record: Option<String>,
    blob: Option<String>,
}
pub(super) struct Review {
    pub number: u64,
    pub state: &'static str,
}
fn sha(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| s.len() == 40 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .context("invalid GitHub revision")
}
fn metadata_path(id: &str) -> String {
    format!("packages/{}.toml", id.replace('.', "/"))
}
pub(super) fn branch(id: &str, version: &str) -> String {
    format!(
        "forma-publish-{}",
        cache::digest(format!("{id}@{version}").as_bytes())
    )
}

impl Snapshot {
    pub fn accepted(&self, version: &str) -> Result<Option<(&'static str, String)>> {
        let Some(text) = &self.record else {
            return Ok(None);
        };
        let record: toml::Value = toml::from_str(text)?;
        let Some(entry) = record["versions"].get(version) else {
            return Ok(None);
        };
        let state = if record["package"]["status"].as_str() == Some("suspended") {
            "Suspended"
        } else if entry["yanked"].as_bool() == Some(true) {
            "Yanked"
        } else {
            "Published"
        };
        Ok(Some((
            state,
            entry["sha256"]
                .as_str()
                .context("missing digest")?
                .to_string(),
        )))
    }
}

impl Session<'_> {
    fn get(&self, path: &str) -> Result<Value> {
        self.github.get(self.token, path)
    }
    fn login(&self) -> Result<&str> {
        self.user
            .username
            .as_deref()
            .context("GitHub login required")
    }
    fn fork(&self) -> Result<String> {
        Ok(format!("/repos/{}/registry", self.login()?))
    }
    fn contents(&self, repo: &str, id: &str, revision: &str) -> Result<Option<(String, String)>> {
        let path = metadata_path(id);
        let Some(data) = self.github.optional(
            self.token,
            &format!("{repo}/contents/{path}?ref={revision}"),
        )?
        else {
            return Ok(None);
        };
        ensure!(
            data["type"] == "file" && data["encoding"] == "base64" && data["path"] == path,
            "invalid GitHub registry file"
        );
        let encoded = data["content"]
            .as_str()
            .context("missing package metadata")?
            .replace('\n', "");
        let text = String::from_utf8(STANDARD.decode(encoded)?)?;
        crate::registry::validate_publication(id, &text)?;
        Ok(Some((text, sha(&data["sha"])?.into())))
    }
    pub fn snapshot(&self, id: &str) -> Result<Snapshot> {
        package_id(id)?;
        let repo = self.get(UPSTREAM)?;
        ensure!(
            repo["default_branch"] == "main",
            "unexpected registry default branch"
        );
        let revision = sha(&self.get(&format!("{UPSTREAM}/commits/main"))?["sha"])?.to_string();
        let (record, blob) = self.contents(UPSTREAM, id, &revision)?.unzip();
        Ok(Snapshot {
            revision,
            repo_id: repo["id"].as_u64().context("missing registry ID")?,
            record,
            blob,
        })
    }
    pub fn authorize(&self, snap: &Snapshot, plan: &Plan) -> Result<&'static str> {
        let p = &plan.manifest.package;
        let base = format!("{}/{}/", self.github.raw, snap.revision);
        #[cfg(test)]
        let cache = match self.cache {
            Some(dir) => Cache::at(dir)?,
            None => Cache::open()?,
        };
        #[cfg(not(test))]
        let cache = Cache::open()?;
        let mut registry = Registry::with_cache(&base, false, cache)?;
        let role = namespace::lookup(&registry, package_id(&p.id)?)?.permission(self.user)?;
        resolver::resolve(
            plan.manifest.dependencies.clone(),
            &mut Default::default(),
            &[],
            |dep| {
                if dep == p.id {
                    return Ok(vec![]);
                }
                registry.candidates(dep, None)
            },
        )
        .context("cannot resolve published dependencies")?;
        Ok(role)
    }
    pub fn destinations(&self, snap: &Snapshot, plan: &Plan) -> Result<String> {
        let details = self
            .get(&self.fork()?)
            .context("an existing personal fork of FormaGame/registry is required")?;
        ensure!(
            details["fork"] == true
                && details["parent"]["id"] == snap.repo_id
                && details["owner"]["id"]
                    .as_u64()
                    .is_some_and(|v| v.to_string() == self.user.account_id)
                && details["id"].as_u64().is_some_and(|i| i != snap.repo_id),
            "untrusted registry fork"
        );
        let repo = self.get(&format!("/repos/{}", plan.repo))?;
        ensure!(
            repo["private"] == false
                && repo["archived"] == false
                && repo["permissions"]["push"] == true
                && repo["full_name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&plan.repo)),
            "expected a writable public package repository"
        );
        let default = repo["default_branch"]
            .as_str()
            .context("missing repository branch")?;
        let encoded: String = url::form_urlencoded::byte_serialize(default.as_bytes()).collect();
        Ok(sha(&self.get(&format!("/repos/{}/commits/{encoded}", plan.repo))?["sha"])?.into())
    }
    pub fn review(&self, branch: &str) -> Result<Option<Review>> {
        let head = format!("{}:{branch}", self.login()?);
        let list = self.get(&format!("{UPSTREAM}/pulls?state=all&base=main&head={head}"))?;
        let prs = list.as_array().context("invalid pull request list")?;
        let Some(pr) = prs.first() else {
            return Ok(None);
        };
        ensure!(
            prs.len() == 1 && pr["head"]["label"] == head && pr["base"]["ref"] == "main",
            "ambiguous registry submissions"
        );
        let state = match pr["state"].as_str() {
            Some("open") => "Pending review",
            Some("closed") if pr["merged_at"].is_null() => "Rejected",
            Some("closed") => "Merged, awaiting registry confirmation",
            _ => anyhow::bail!("invalid submission state"),
        };
        Ok(Some(Review {
            number: pr["number"].as_u64().context("missing submission number")?,
            state,
        }))
    }

    pub fn release(&self, plan: &Plan) -> Result<Option<Value>> {
        self.github.optional(
            self.token,
            &format!("/repos/{}/releases/tags/{}", plan.repo, plan.tag),
        )
    }
    pub fn create_release(&self, plan: &Plan, target: &str) -> Result<Value> {
        let v = semver::Version::parse(&plan.manifest.package.version)?;
        let settings = json!({
            "tag_name":plan.tag, "name":plan.tag, "target_commitish":target,
            "draft":false, "prerelease":!v.pre.is_empty(), "make_latest":"false"
        });
        self.github.request(
            self.token,
            "POST",
            &format!("/repos/{}/releases", plan.repo),
            Some(settings),
        )
    }
    fn verify_asset(plan: &Plan, asset: &Asset, remote: &Value) -> Result<()> {
        ensure!(
            remote["name"] == asset.name
                && remote["state"] == "uploaded"
                && remote["size"] == asset.bytes.len()
                && remote["digest"] == format!("sha256:{}", asset.hash)
                && remote["browser_download_url"] == plan.url(asset),
            "conflicting or unverifiable release asset {}",
            asset.name
        );
        Ok(())
    }
    pub fn assets(&self, plan: &Plan, release: &Value, upload: bool) -> Result<usize> {
        ensure!(
            release["tag_name"] == plan.tag && release["draft"] == false,
            "unexpected release tag or draft"
        );
        let id = release["id"].as_u64().context("missing release ID")?;
        let path = format!("/repos/{}/releases/{id}/assets?per_page=100", plan.repo);
        let list = self.get(&path)?;
        let items = list.as_array().context("invalid asset list")?;
        ensure!(
            items.len() < 100,
            "release asset list too large to verify safely"
        );
        let mut missing = vec![];
        for asset in &plan.assets {
            let mut matching = items.iter().filter(|r| r["name"] == asset.name);
            if let Some(found) = matching.next() {
                ensure!(matching.next().is_none(), "duplicate release asset");
                Self::verify_asset(plan, asset, found)?;
            } else {
                missing.push(asset);
            }
        }
        if upload {
            for asset in &missing {
                let response = self
                    .github
                    .upload(self.token, &plan.repo, id, &asset.name, &asset.bytes)
                    .with_context(|| format!("upload failed for {}", asset.name))?;
                Self::verify_asset(plan, asset, &response)?;
            }
            if !missing.is_empty() {
                ensure!(
                    self.assets(plan, release, false)? == 2,
                    "incomplete release after upload"
                );
            }
            return Ok(2);
        }
        Ok(2 - missing.len())
    }

    fn head(&self, branch: &str) -> Result<Option<String>> {
        self.github
            .optional(
                self.token,
                &format!("{}/git/ref/heads/{branch}", self.fork()?),
            )?
            .map(|v| Ok(sha(&v["object"]["sha"])?.into()))
            .transpose()
    }
    pub fn check_pending(
        &self,
        plan: &Plan,
        branch: &str,
        snap: &Snapshot,
        saved_id: Option<u64>,
    ) -> Result<()> {
        let release = self.release(plan)?.context("pending release missing")?;
        ensure!(
            saved_id.is_none_or(|id| release["id"] == id),
            "pending release replaced"
        );
        ensure!(
            self.assets(plan, &release, false)? == 2,
            "pending release assets incomplete"
        );
        let time = release["published_at"]
            .as_str()
            .context("missing release timestamp")?;
        let expected = plan.metadata(snap.record.as_deref(), &self.user.account_id, time)?;
        let head = self
            .head(branch)?
            .context("pending submission branch unavailable")?;
        let comparison = self.get(&format!(
            "{}/compare/{}...{head}?per_page=1",
            self.fork()?,
            snap.revision
        ))?;
        ensure!(
            comparison["ahead_by"] == 1,
            "unexpected pending submission history"
        );
        let base = sha(&comparison["merge_base_commit"]["sha"])?;
        self.verify_commit(plan, branch, &head, base, &expected)
    }
    pub fn submit(&self, snap: &Snapshot, plan: &Plan, branch: &str, text: &str) -> Result<Review> {
        let p = &plan.manifest.package;
        let fork = self.fork()?;
        let path = metadata_path(&p.id);
        let title = format!("Register {}@{}", p.id, p.version);
        let (revision, base) = match self.head(branch)? {
            None => {
                self.github.request(
                    self.token,
                    "POST",
                    &format!("{fork}/git/refs"),
                    Some(json!({"ref":format!("refs/heads/{branch}"),"sha":snap.revision})),
                )?;
                (snap.revision.clone(), snap.revision.clone())
            }
            Some(head) if head == snap.revision => (head, snap.revision.clone()),
            Some(head) => {
                // A previous attempt may have branched before unrelated upstream
                // commits. Trust the actual merge base, never a local revision.
                let comparison = self.get(&format!(
                    "{fork}/compare/{}...{head}?per_page=1",
                    snap.revision
                ))?;
                let base = sha(&comparison["merge_base_commit"]["sha"])?.to_owned();
                ensure!(
                    comparison["ahead_by"].as_u64().is_some_and(|n| n <= 1),
                    "unexpected additional commits on submission branch"
                );
                if base != snap.revision {
                    let prior = self.contents(UPSTREAM, &p.id, &base)?.map(|(_, blob)| blob);
                    ensure!(
                        prior == snap.blob,
                        "package metadata changed since the original submission branch"
                    );
                }
                (head, base)
            }
        };
        let commit = if revision == base {
            let mut data = json!({"message":title,"branch":branch,"content":STANDARD.encode(text)});
            if let Some(blob) = &snap.blob {
                data["sha"] = json!(blob);
            }
            let response = self.github.request(
                self.token,
                "PUT",
                &format!("{fork}/contents/{path}"),
                Some(data),
            )?;
            sha(&response["commit"]["sha"])?.to_owned()
        } else {
            revision
        };
        self.verify_commit(plan, branch, &commit, &base, text)?;
        if let Some(existing) = self.review(branch)? {
            return Ok(existing);
        }
        let result = self.github.request(
            self.token,
            "POST",
            &format!("{UPSTREAM}/pulls"),
            Some(json!({"title":title,"head":format!("{}:{branch}",self.login()?),"base":"main"})),
        )?;
        Ok(Review {
            number: result["number"]
                .as_u64()
                .context("missing submission number")?,
            state: "Pending review",
        })
    }
    fn verify_commit(
        &self,
        plan: &Plan,
        branch: &str,
        commit: &str,
        base: &str,
        text: &str,
    ) -> Result<()> {
        let p = &plan.manifest.package;
        let fork = self.fork()?;
        let path = metadata_path(&p.id);
        // Also verify a recovered commit before proposing it. Never submit unrelated changes.
        let delta = self.get(&format!("{fork}/commits/{commit}"))?;
        ensure!(
            delta["parents"].as_array().is_some_and(|a| a.len() == 1)
                && delta["parents"][0]["sha"] == base
                && delta["files"].as_array().is_some_and(|a| a.len() == 1)
                && delta["files"][0]["filename"] == path
                && matches!(
                    delta["files"][0]["status"].as_str(),
                    Some("added" | "modified")
                ),
            "unexpected registry branch changes or outdated base"
        );
        ensure!(
            self.contents(&fork, &p.id, commit)?
                .is_some_and(|(actual, _)| actual == text)
                && self.head(branch)?.as_deref() == Some(commit),
            "submission branch changed or contains different metadata"
        );
        Ok(())
    }
}
