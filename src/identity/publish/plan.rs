use crate::{archive::Project, cache::digest, package_id, registry};
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde_json::{Value, json};
use std::path::Path;
use toml_edit::{Array, DocumentMut, Item, Table, value};

pub(crate) struct Asset {
    pub name: String,
    pub bytes: Vec<u8>,
    pub hash: String,
}
impl Asset {
    fn new(name: String, bytes: Vec<u8>) -> Self {
        Self {
            name,
            hash: digest(&bytes),
            bytes,
        }
    }
}

pub(crate) struct Plan {
    pub manifest: crate::manifest::Manifest,
    pub repo: String,
    pub tag: String,
    pub assets: [Asset; 2],
    pub files: usize,
}
fn clean(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}
fn repository(raw: &str) -> Result<String> {
    let repo = raw
        .strip_prefix("https://github.com/")
        .context("expected https://github.com/OWNER/REPO")?
        .trim_end_matches('/');
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let (owner, name) = repo
        .split_once('/')
        .context("missing GitHub repository name")?;
    ensure!(
        super::super::valid_login(owner)
            && (1..=100).contains(&name.len())
            && !matches!(name, "." | "..")
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
            && !repo.eq_ignore_ascii_case("FormaGame/registry"),
        "invalid GitHub package repository"
    );
    Ok(repo.into())
}

impl Plan {
    pub fn build(root: &Path, monorepo: bool) -> Result<Self> {
        Self::from_project(Project::load(root)?, monorepo)
    }
    pub(crate) fn from_project(project: Project, monorepo: bool) -> Result<Self> {
        let p = &project.manifest().package;
        ensure!(
            p.description.as_deref().is_some_and(clean) && clean(&p.name),
            "publishing requires a nonempty name and description"
        );
        ensure!(
            p.license.as_deref().is_none_or(clean) && p.capabilities.iter().all(|s| clean(s)),
            "invalid distribution metadata"
        );
        let repo = repository(
            p.repository
                .as_deref()
                .context("publishing requires package.repository")?,
        )?;
        ensure!(
            Version::parse(&p.version)?.build.is_empty(),
            "GitHub asset names cannot preserve SemVer build metadata"
        );
        ensure!(
            project.manifest().artifact_role.is_none(),
            "role-specific artifacts cannot be published as full packages"
        );
        project.check_distribution_secrets()?;
        let tag = if monorepo {
            format!("{}-v{}", p.id, p.version)
        } else {
            format!("v{}", p.version)
        };
        let stem = format!("{}-{}", p.id, p.version);
        let archive = Asset::new(format!("{stem}.forma"), project.encode()?);
        let checksum = Asset::new(
            format!("{stem}.sha256"),
            format!("{}  {}\n", archive.hash, archive.name).into_bytes(),
        );
        let files = project.names().count();
        Ok(Self {
            repo,
            tag,
            assets: [archive, checksum],
            files,
            manifest: project.into_manifest(),
        })
    }

    pub fn url(&self, asset: &Asset) -> String {
        format!(
            "https://github.com/{}/releases/download/{}/{}",
            self.repo, self.tag, asset.name
        )
    }

    pub fn summary(&self) -> Value {
        let p = &self.manifest.package;
        json!({"package":p.id,"version":p.version,"type":p.kind,"registry":"official","repository":self.repo,"tag":self.tag,
        "files":self.files,"dependencies":self.manifest.dependencies.len(),"size":self.assets[0].bytes.len(),"sha256":self.assets[0].hash})
    }

    pub fn metadata(&self, prior: Option<&str>, account: &str, time: &str) -> Result<String> {
        let p = &self.manifest.package;
        let mut doc = if let Some(text) = prior {
            registry::validate_publication(&p.id, text)?;
            let doc = text.parse::<DocumentMut>()?;
            ensure!(
                doc["package"]["type"].as_str() == Some(&p.kind)
                    && doc["package"]["status"].as_str() != Some("suspended"),
                "package type changed or package suspended"
            );
            doc
        } else {
            let mut doc = DocumentMut::new();
            doc["schema"] = value(1);
            doc["package"] = Item::Table(Table::new());
            doc["package"]["id"] = value(&p.id);
            doc["package"]["namespace"] = value(package_id(&p.id)?);
            doc["package"]["type"] = value(&p.kind);
            doc["package"]["status"] = value("active");
            doc["versions"] = Item::Table(Table::new());
            doc
        };
        let package = doc["package"]
            .as_table_like_mut()
            .context("expected package table")?;
        package.insert("name", value(&p.name));
        package.insert("description", value(p.description.as_deref().unwrap()));
        package.insert("repository", value(p.repository.as_deref().unwrap()));
        package.remove("latest");
        for (key, field) in [("license", &p.license), ("documentation", &p.documentation)] {
            if let Some(text) = field {
                package.insert(key, value(text));
            } else {
                package.remove(key);
            }
        }
        let versions = doc["versions"]
            .as_table_mut()
            .context("expected versions table")?;
        ensure!(
            !versions.contains_key(&p.version),
            "published versions are immutable"
        );
        let mut entry = Table::new();
        entry["url"] = value(self.url(&self.assets[0]));
        entry["size"] = value(self.assets[0].bytes.len() as i64);
        entry["sha256"] = value(&self.assets[0].hash);
        entry["manifest_schema"] = value(self.manifest.schema as i64);
        entry["yanked"] = value(false);
        entry["publisher"] = value(format!("github:{account}"));
        entry["published_at"] = value(time.parse::<toml_edit::Datetime>()?);
        if let Some(runtime) = &p.runtime {
            entry["runtime"] = value(runtime);
        }
        entry["capabilities"] = value(p.capabilities.iter().map(String::as_str).collect::<Array>());
        let mut deps = Table::new();
        for (id, req) in &self.manifest.dependencies {
            deps.insert(id, value(req));
        }
        entry["dependencies"] = Item::Table(deps);
        versions.insert(&p.version, Item::Table(entry));
        let text = doc.to_string();
        registry::validate_publication(&p.id, &text)?;
        Ok(text)
    }
}
