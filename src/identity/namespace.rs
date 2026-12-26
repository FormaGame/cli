use super::{Account, github::Github, valid_login};
use crate::{namespace, registry::Registry, transport::NotFound};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    schema: u32,
    pub(crate) namespace: Details,
    pub(crate) owner: Account,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) maintainers: Vec<Account>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) contributors: Vec<Account>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Details {
    pub(crate) id: String,
    display_name: String,
    pub(crate) status: String,
}

impl Record {
    pub fn validate(&self, id: &str) -> Result<()> {
        namespace(id)?;
        let n = &self.namespace;
        ensure!(
            self.schema == 1
                && n.id == id
                && !n.display_name.trim().is_empty()
                && !n.display_name.chars().any(char::is_control)
                && matches!(n.status.as_str(), "active" | "suspended"),
            "invalid namespace record"
        );
        let mut seen = BTreeSet::new();
        for member in std::iter::once(&self.owner)
            .chain(&self.maintainers)
            .chain(&self.contributors)
        {
            ensure!(
                member.provider == "github"
                    && member
                        .account_id
                        .parse::<u64>()
                        .is_ok_and(|i| i > 0 && i.to_string() == member.account_id)
                    && member.username.as_deref().is_none_or(valid_login)
                    && seen.insert(&member.account_id),
                "invalid or duplicate namespace member"
            );
        }
        Ok(())
    }
    pub fn role(&self, user: &Account) -> Option<&'static str> {
        if user.same(&self.owner) {
            Some("Owner")
        } else if self.maintainers.iter().any(|a| a.same(user)) {
            Some("Maintainer")
        } else if self.contributors.iter().any(|a| a.same(user)) {
            Some("Contributor")
        } else {
            None
        }
    }
    pub fn permission(&self, user: &Account) -> Result<&'static str> {
        ensure!(self.namespace.status == "active", "namespace suspended");
        self.role(user)
            .filter(|role| matches!(*role, "Owner" | "Maintainer"))
            .context("no publisher permission")
    }
    pub fn show(&self) {
        println!(
            "{} ({}) · {}",
            self.namespace.id, self.namespace.display_name, self.namespace.status
        );
        println!("Owner  {}", self.owner.label());
        for c in &self.contributors {
            println!("Contributor  {}", c.label());
        }
        for m in &self.maintainers {
            println!("Maintainer  {}", m.label());
        }
    }
}

pub(super) fn lookup(reg: &Registry, id: &str) -> Result<Record> {
    namespace(id)?;
    reg.metadata(&format!("namespaces/{id}.toml"), |r: &Record| {
        r.validate(id)
    })
}

#[derive(Deserialize)]
struct Index {
    schema: u32,
    namespaces: Vec<String>,
}
pub(super) fn list(reg: &Registry, user: &Account) -> Result<()> {
    let index: Index = reg.metadata("namespaces.toml", |idx: &Index| {
        ensure!(
            idx.schema == 1 && idx.namespaces.len() <= 512,
            "unsupported namespace index"
        );
        let mut seen = BTreeSet::new();
        for name in &idx.namespaces {
            namespace(name)?;
            ensure!(seen.insert(name), "duplicate namespace");
        }
        Ok(())
    })?;
    for name in index.namespaces {
        let r = lookup(reg, &name)?;
        if let Some(role) = r.role(user) {
            println!("{name}  {role}  {}", r.namespace.status);
        }
    }
    Ok(())
}

pub(super) fn proposal(reg: &Registry, id: &str, user: &Account) -> Result<String> {
    namespace(id)?;
    ensure!(
        !matches!(id, "forma" | "formagame") && !reg.reserved.iter().any(|r| r == id),
        "reserved namespace"
    );
    match lookup(reg, id) {
        Ok(_) => bail!("namespace already claimed"),
        Err(e) if e.is::<NotFound>() => (),
        Err(e) => return Err(e),
    }
    let record = Record {
        schema: 1,
        namespace: Details {
            id: id.into(),
            display_name: id.into(),
            status: "active".into(),
        },
        owner: user.clone(),
        maintainers: vec![],
        contributors: vec![],
    };
    record.validate(id)?;
    Ok(toml::to_string_pretty(&record)?)
}

// Only a personal fork of the fixed upstream is writable. Start from a
// pinned upstream commit and never update an existing branch or file.
pub(super) fn submit(
    github: &Github,
    token: &str,
    account: &Account,
    id: &str,
    snapshot: impl FnOnce(&str) -> Result<Registry>,
) -> Result<u64> {
    namespace(id)?;
    let login = account
        .username
        .as_deref()
        .filter(|s| valid_login(s))
        .context("missing login")?;
    let upstream = "/repos/FormaGame/registry";
    let repo = github.get(token, upstream)?;
    let upstream_id = repo["id"]
        .as_u64()
        .context("missing upstream repository ID")?;
    ensure!(
        repo["default_branch"] == "main",
        "unexpected registry default branch"
    );
    let head = github.get(token, &format!("{upstream}/commits/main"))?;
    let sha = head["sha"].as_str().context("missing registry revision")?;
    ensure!(
        sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid registry revision"
    );
    let content = proposal(&snapshot(sha)?, id, account)?;
    let fork = format!("/repos/{login}/registry");
    let details = github
        .get(token, &fork)
        .context("an existing personal fork of FormaGame/registry is required")?;
    ensure!(
        details["fork"] == true
            && details["parent"]["id"] == upstream_id
            && details["owner"]["id"]
                .as_u64()
                .is_some_and(|v| v.to_string() == account.account_id)
            && details["id"].as_u64().is_some_and(|i| i != upstream_id),
        "untrusted registry fork"
    );
    let branch = format!("forma-claim-{id}-{}", &sha[..12]);
    let path = format!("namespaces/{id}.toml");
    let title = format!("Claim namespace {id}");
    github
        .request(
            token,
            "POST",
            &format!("{fork}/git/refs"),
            Some(json!({"ref":format!("refs/heads/{branch}"),"sha":sha})),
        )
        .context("cannot create claim branch. Check fork access and existing claims")?;
    let uploaded = github
        .request(
            token,
            "PUT",
            &format!("{fork}/contents/{path}"),
            Some(json!({"message":title,"content":STANDARD.encode(content),"branch":branch})),
        )
        .context("claim branch created but record upload failed")?;
    let commit = &uploaded["commit"];
    ensure!(
        uploaded["content"]["path"] == path
            && commit["parents"]
                .as_array()
                .is_some_and(|parents| parents.len() == 1 && parents[0]["sha"] == sha)
            && commit["sha"]
                .as_str()
                .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())),
        "unexpected claim commit or parent"
    );
    let current = github.get(token, &format!("{fork}/git/ref/heads/{branch}"))?;
    ensure!(
        current["object"]["sha"] == commit["sha"],
        "claim branch changed"
    );
    let result = github
        .request(
            token,
            "POST",
            &format!("{upstream}/pulls"),
            Some(json!({"title":title,"head":format!("{login}:{branch}"),"base":"main"})),
        )
        .context("claim branch prepared but pull request failed")?;
    result["number"]
        .as_u64()
        .context("missing claim pull request number")
}
