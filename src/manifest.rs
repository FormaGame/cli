use crate::{package_id, reserved_file};
use anyhow::{Context, Result, ensure};
use glob::{MatchOptions, Pattern};
use semver::{Version, VersionReq};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u32,
    pub artifact_role: Option<String>,
    #[serde(default)]
    pub distribution: Scripts,
    pub package: Package,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    #[serde(default)]
    pub scripts: Scripts,
    #[serde(default)]
    pub files: Files,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub description: Option<String>,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub documentation: Option<String>,
    pub repository: Option<String>,
    pub issues: Option<String>,
    pub icon: Option<String>,
    pub runtime: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub screenshots: Vec<String>,
}
#[derive(Default, Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Scripts {
    pub client: Vec<String>,
    pub server: Vec<String>,
    pub shared: Vec<String>,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Files {
    pub include: Option<Vec<String>>,
    pub exclude: Vec<String>,
}

pub fn parse(bytes: &[u8]) -> Result<Manifest> {
    ensure!(bytes.len() <= 256 * 1024, "package.toml exceeds 256 KiB");
    let text = std::str::from_utf8(bytes)?;
    let shape: toml::Table = toml::from_str(text).map_err(|e| {
        anyhow::anyhow!(
            "invalid package.toml near byte {}",
            e.span().map_or(0, |s| s.start)
        )
    })?;
    for key in [
        "package",
        "scripts",
        "distribution",
        "files",
        "dependencies",
    ] {
        ensure!(
            shape.get(key).is_none_or(toml::Value::is_table),
            "expected [{key}] table"
        );
    }
    let m: Manifest = toml::from_str(text).map_err(|e| {
        anyhow::anyhow!(
            "invalid package.toml near byte {}",
            e.span().map_or(0, |s| s.start)
        )
    })?;
    let p = &m.package;
    ensure!(m.schema == 1, "unsupported package schema");
    ensure!(
        matches!(m.artifact_role.as_deref(), None | Some("client" | "server")),
        "unknown artifact role"
    );
    package_id(&p.id)?;
    ensure!(
        matches!(p.kind.as_str(), "resource" | "bundle"),
        "unsupported package type"
    );
    if p.kind == "bundle" {
        ensure!(
            m.scripts.client.is_empty()
                && m.scripts.server.is_empty()
                && m.scripts.shared.is_empty(),
            "bundles cannot declare scripts"
        );
    }
    ensure!(
        !p.name.trim().is_empty() && !p.name.chars().any(char::is_control),
        "invalid package name"
    );
    ensure!(m.dependencies.len() <= 256, "too many dependencies");
    for list in [&p.keywords, &p.authors, &p.categories, &p.capabilities] {
        ensure!(
            list.iter()
                .all(|s| !s.trim().is_empty() && !s.chars().any(char::is_control)),
            "invalid package metadata"
        );
    }
    Version::parse(&p.version).context("invalid package version")?;
    ensure!(p.version.len() <= 96, "version too long");
    for link in [&p.homepage, &p.repository, &p.documentation, &p.issues]
        .into_iter()
        .flatten()
    {
        let u = crate::transport::url(link).context("invalid metadata URL")?;
        ensure!(
            u.scheme() == "https"
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none(),
            "expected public HTTPS metadata URL without credentials, query or fragment"
        );
    }
    if let Some(runtime) = &p.runtime {
        VersionReq::parse(runtime).context("invalid runtime requirement")?;
    }
    for (id, req) in &m.dependencies {
        package_id(id)?;
        ensure!(id != &p.id, "self dependency");
        VersionReq::parse(req).with_context(|| format!("invalid requirement for {id}"))?;
    }
    Ok(m)
}

pub fn safe_path(path: &str) -> Result<()> {
    ensure!(
        path.len() <= 512
            && path.split('/').all(|s| !s.is_empty()
                && !s.starts_with('.')
                && !s.ends_with(['.', ' '])
                && s.len() <= 255
                && s.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
                && !s.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                && !reserved_file(s)),
        "unsafe package path {path:?}"
    );
    Ok(())
}

pub fn excluded(path: &str) -> bool {
    path.split('/').any(|s| {
        let lower = s.to_ascii_lowercase();
        let n = lower.as_str();
        n.starts_with('.')
            || matches!(
                n,
                "dist"
                    | "target"
                    | "node_modules"
                    | "id_rsa"
                    | "id_ed25519"
                    | "forma.lock"
                    | "credentials"
                    | "secrets"
            )
            || n.starts_with("credentials.")
            || n.starts_with("secrets.")
            || matches!(
                n.rsplit('.').next(),
                Some(
                    "pem"
                        | "key"
                        | "p12"
                        | "pfx"
                        | "env"
                        | "forma"
                        | "sha256"
                        | "exe"
                        | "dll"
                        | "dylib"
                        | "so"
                        | "bat"
                        | "cmd"
                        | "sh"
                )
            )
    })
}

pub struct Selection {
    include: Vec<Pattern>,
    exclude: Vec<Pattern>,
}
impl Selection {
    pub fn new(m: &Manifest) -> Result<Self> {
        fn patterns(list: &[String]) -> Result<Vec<Pattern>> {
            list.iter()
                .map(|s| {
                    ensure!(
                        !s.contains(['\\', ':'])
                            && s.split('/').all(|v| !matches!(v, "" | "." | "..")),
                        "invalid file pattern"
                    );
                    Ok(Pattern::new(s)?)
                })
                .collect()
        }
        let include = match &m.files.include {
            Some(list) => patterns(list)?,
            None => [
                "client/**",
                "server/**",
                "shared/**",
                "ui/**",
                "README.md",
                "LICENSE",
            ]
            .map(|s| Pattern::new(s).unwrap())
            .to_vec(),
        };
        Ok(Self {
            include,
            exclude: patterns(&m.files.exclude)?,
        })
    }
    pub fn contains(&self, path: &str) -> bool {
        let matches = |p: &Pattern| {
            p.matches_with(
                path,
                MatchOptions {
                    require_literal_separator: true,
                    ..MatchOptions::new()
                },
            )
        };
        path == "package.toml"
            || (!excluded(path)
                && self.include.iter().any(matches)
                && !self.exclude.iter().any(matches))
    }
}

impl Manifest {
    pub fn check_files(&self, names: &BTreeSet<&str>) -> Result<()> {
        let scripts = &self.scripts;
        let mut declared = BTreeSet::new();
        for file in scripts
            .client
            .iter()
            .chain(&scripts.server)
            .chain(&scripts.shared)
        {
            ensure!(declared.insert(file), "duplicate script {file}");
            ensure!(file.ends_with(".lua"), "expected .lua script");
            safe_path(file)?;
            ensure!(
                names.contains(file.as_str()),
                "missing or excluded script {file}"
            );
        }
        for file in self.package.icon.iter().chain(&self.package.screenshots) {
            safe_path(file)?;
            ensure!(
                names.contains(file.as_str()),
                "missing or excluded image {file}"
            );
        }
        Ok(())
    }
}
