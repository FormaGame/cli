//! Read-only static registry and artifact providers.
use crate::{
    archive::Project,
    cache::{self, Cache},
    namespace, package_id,
    resolver::{Candidate, Pin, Requirements},
    transport::{self, Http},
};
use anyhow::{Context, Result, bail, ensure};
use semver::{Version, VersionReq};
use serde::{Deserialize, de::DeserializeOwned};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

pub(crate) const OFFICIAL: &str = "https://raw.githubusercontent.com/FormaGame/registry/main/";
pub(crate) fn base(raw: &str) -> Result<Url> {
    let raw = if raw == "official" { OFFICIAL } else { raw };
    let mut url = transport::url(raw)?;
    if !url.path().ends_with('/') {
        url.path_segments_mut()
            .map_err(|_| anyhow::anyhow!("expected registry base URL"))?
            .push("");
    }
    Ok(url)
}

#[derive(Deserialize)]
struct Config {
    schema: u32,
    registry: Identity,
    policy: Policy,
    namespaces: Namespaces,
}
impl Config {
    fn check(&self) -> Result<()> {
        let p = &self.policy;
        ensure!(
            self.schema == 1
                && clean(&self.registry.name)
                && p.require_namespace
                && p.require_checksum
                && p.immutable_versions
                && p.require_review,
            "unsupported registry schema or policy"
        );
        namespace(&self.registry.id)?;
        for name in &self.namespaces.reserved {
            namespace(name)?;
        }
        Ok(())
    }
}
pub(crate) fn reserved(text: &str) -> Result<Vec<String>> {
    let cfg: Config = toml::from_str(text)?;
    cfg.check()?;
    Ok(cfg.namespaces.reserved)
}
#[derive(Deserialize)]
struct Identity {
    id: String,
    name: String,
}
#[derive(Deserialize)]
struct Policy {
    require_namespace: bool,
    require_checksum: bool,
    immutable_versions: bool,
    require_review: bool,
    #[serde(default)]
    allow_locked_yanked: bool,
}
#[derive(Deserialize)]
struct Namespaces {
    reserved: Vec<String>,
}

#[derive(Deserialize)]
pub(crate) struct Record {
    pub(crate) schema: u32,
    pub(crate) package: Package,
    pub(crate) versions: BTreeMap<String, Release>,
}
#[derive(Deserialize)]
pub(crate) struct Package {
    pub(crate) id: String,
    pub(crate) namespace: String,
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) repository: String,
    pub(crate) license: Option<String>,
    pub(crate) documentation: Option<String>,
    pub(crate) status: String,
    replacement: Option<String>,
    #[serde(rename = "type")]
    pub(crate) kind: String,
}
#[derive(Deserialize)]
pub(crate) struct Release {
    pub(crate) url: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
    pub(crate) manifest_schema: u32,
    pub(crate) yanked: bool,
    pub(crate) dependencies: Requirements,
    pub(crate) runtime: Option<String>,
    pub(crate) publisher: String,
    pub(crate) published_at: toml::value::Datetime,
    pub(crate) capabilities: Option<Vec<String>>,
}
#[derive(Deserialize)]
struct Index {
    schema: u32,
    packages: Vec<Summary>,
}
#[derive(Deserialize)]
struct Summary {
    id: String,
    name: String,
    description: String,
    #[serde(rename = "type")]
    kind: String,
    latest: Option<String>,
    status: String,
}

fn clean(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control)
}
fn status(s: &str) -> bool {
    matches!(s, "active" | "deprecated" | "suspended")
}
fn kind(s: &str) -> bool {
    matches!(s, "resource" | "bundle")
}
pub(crate) fn validate_publication(id: &str, text: &str) -> Result<()> {
    parse_publication(id, text).map(|_| ())
}
pub(crate) fn parse_publication(id: &str, text: &str) -> Result<Record> {
    ensure!(
        text.len() <= 700_000,
        "package metadata exceeds GitHub contents limit"
    );
    let record: Record =
        toml::from_str(text).map_err(|_| anyhow::anyhow!("invalid package registry record"))?;
    record.check(id, &Http::new(base(OFFICIAL)?))?;
    Ok(record)
}

impl Record {
    fn check(&self, id: &str, http: &Http) -> Result<()> {
        let p = &self.package;
        ensure!(
            self.schema == 1
                && p.id == id
                && p.namespace == package_id(id)?
                && clean(&p.name)
                && clean(&p.description)
                && kind(&p.kind)
                && status(&p.status),
            "invalid package metadata or unsupported schema"
        );
        for link in std::iter::once(&p.repository).chain(&p.documentation) {
            ensure!(
                transport::url(link)?.scheme() == "https",
                "invalid project URL"
            );
        }
        ensure!(p.license.as_deref().is_none_or(clean), "invalid license");
        if let Some(id) = &p.replacement {
            package_id(id)?;
            ensure!(
                id != &p.id && p.status == "deprecated",
                "invalid recommended replacement"
            );
        }
        ensure!(self.versions.len() <= 2048, "too many published versions");
        let mut seen = BTreeSet::new();
        for (name, r) in &self.versions {
            let mut version = Version::parse(name)?;
            version.build = semver::BuildMetadata::EMPTY;
            ensure!(
                seen.insert(version) && name.len() <= 96,
                "ambiguous or invalid version"
            );
            ensure!(
                r.manifest_schema == 1
                    && cache::valid(&r.sha256)
                    && (1..=cache::ARCHIVE).contains(&r.size),
                "invalid artifact metadata"
            );
            ensure!(
                clean(&r.publisher)
                    && r.publisher
                        .split_once(':')
                        .is_some_and(|(p, a)| !p.is_empty() && !a.is_empty())
                    && r.published_at.date.is_some()
                    && r.published_at.time.is_some()
                    && matches!(
                        r.published_at.offset,
                        Some(toml::value::Offset::Z | toml::value::Offset::Custom { minutes: 0 })
                    ),
                "invalid publication metadata"
            );
            http.validate(&transport::url(&r.url)?)?;
            if let Some(req) = &r.runtime {
                VersionReq::parse(req)?;
            }
            if let Some(caps) = &r.capabilities {
                ensure!(caps.iter().all(|s| clean(s)), "invalid capabilities");
            }
            ensure!(r.dependencies.len() <= 256, "too many dependencies");
            for (dep, req) in &r.dependencies {
                package_id(dep)?;
                ensure!(dep != id && clean(req), "invalid dependency");
                VersionReq::parse(req)?;
            }
        }
        Ok(())
    }

    fn versions(&self) -> Vec<Version> {
        let mut versions: Vec<_> = self
            .versions
            .keys()
            .map(|v| Version::parse(v).expect("validated version"))
            .collect();
        versions.sort_by(|a, b| b.cmp(a));
        versions
    }
}

pub(crate) trait RegistryProvider {
    fn candidates(&mut self, id: &str, previous: Option<&Pin>) -> Result<Vec<Candidate>>;
}
pub(crate) trait ArtifactProvider {
    fn project(&self, pin: &Pin) -> Result<Project>;
}

pub(crate) struct Registry {
    base: Url,
    http: Http,
    cache: Cache,
    offline: bool,
    source: String,
    pub(crate) reserved: Vec<String>,
    allow_locked_yanked: bool,
    records: BTreeMap<String, Record>,
}

impl Registry {
    pub fn open(raw: &str, offline: bool) -> Result<Self> {
        Self::with_cache(raw, offline, Cache::open()?)
    }
    pub(crate) fn with_cache(raw: &str, offline: bool, cache: Cache) -> Result<Self> {
        let base = base(raw)?;
        let mut result = Self {
            http: Http::new(base.clone()),
            base,
            offline,
            cache,
            source: String::new(),
            reserved: vec![],
            allow_locked_yanked: false,
            records: BTreeMap::new(),
        };
        let cfg: Config = result.metadata("registry.toml", |c: &Config| c.check())?;
        result.reserved = cfg.namespaces.reserved;
        result.allow_locked_yanked = cfg.policy.allow_locked_yanked;
        result.source = format!("registry:{}@{}", cfg.registry.id, result.base);
        Ok(result)
    }
    pub(crate) fn restrict_yank_reuse(&mut self, locked: bool) {
        self.allow_locked_yanked &= locked;
    }
    pub(crate) fn metadata<T: DeserializeOwned>(
        &self,
        path: &str,
        check: impl FnOnce(&T) -> Result<()>,
    ) -> Result<T> {
        let url = self.base.join(path)?;
        let key = cache::digest(url.as_str().as_bytes());
        let data = if self.offline {
            self.cache
                .read(&key, true)
                .with_context(|| format!("offline metadata unavailable for {path}"))?
        } else {
            self.http
                .get(url, cache::META, false)
                .with_context(|| format!("cannot retrieve {path}"))?
        };
        let parsed = toml::from_str(std::str::from_utf8(&data)?)
            .map_err(|_| anyhow::anyhow!("invalid TOML for {path}"))?;
        check(&parsed).with_context(|| format!("invalid {path}"))?;
        if !self.offline {
            self.cache.put(&key, &data, true)?;
        }
        Ok(parsed)
    }

    fn record(&mut self, id: &str, previous: Option<&Pin>) -> Result<&Record> {
        package_id(id)?;
        if !self.records.contains_key(id) {
            ensure!(self.records.len() < 512, "too many registry records");
            let path = format!("packages/{}.toml", id.replace('.', "/"));
            let record = self.metadata(&path, |r: &Record| {
                r.check(id, &self.http)?;
                if let Some(old) = previous {
                    let release = r
                        .versions
                        .get(&old.version)
                        .with_context(|| format!("registry omitted locked {id}@{}", old.version))?;
                    ensure!(
                        old.checksum == release.sha256 && old.origin == release.url,
                        "registry checksum or origin changed for {id}@{}",
                        old.version
                    );
                    ensure!(
                        old.kind == r.package.kind
                            && old.dependencies.iter().eq(release.dependencies.keys()),
                        "registry metadata changed for {id}@{}",
                        old.version
                    );
                }
                Ok(())
            })?;
            if record.package.status == "deprecated" {
                eprintln!("Warning: {id} is deprecated");
                if let Some(replacement) = &record.package.replacement {
                    eprintln!("Recommended replacement: {replacement}");
                }
            }
            self.records.insert(id.to_string(), record);
        }
        Ok(&self.records[id])
    }
}

impl RegistryProvider for Registry {
    fn candidates(&mut self, id: &str, previous: Option<&Pin>) -> Result<Vec<Candidate>> {
        let source = self.source.clone();
        if let Some(old) = previous {
            ensure!(old.source == source, "source changed for {id}");
        }
        let allow_locked = self.allow_locked_yanked;
        let record = self.record(id, previous)?;
        record.candidates(source, previous.filter(|_| allow_locked))
    }
}
impl Record {
    pub(crate) fn candidates(
        &self,
        source: String,
        previous: Option<&Pin>,
    ) -> Result<Vec<Candidate>> {
        let id = self.package.id.as_str();

        ensure!(self.package.status != "suspended", "{id} is suspended");
        let mut choices = vec![];
        for (version, r) in &self.versions {
            if r.yanked
                && !previous.is_some_and(|p| {
                    p.version == *version && p.origin == r.url && p.checksum == r.sha256
                })
            {
                continue;
            }
            let pin = Pin {
                id: id.into(),
                kind: self.package.kind.clone(),
                version: version.clone(),
                source: source.clone(),
                origin: r.url.clone(),
                checksum: r.sha256.clone(),
                dependencies: r.dependencies.keys().cloned().collect(),
            };
            choices.push(Candidate {
                version: Version::parse(version)?,
                pin,
                requires: r.dependencies.clone(),
            });
        }
        Ok(choices)
    }
}

impl ArtifactProvider for Registry {
    fn project(&self, pin: &Pin) -> Result<Project> {
        let r = &self.records[&pin.id].versions[&pin.version];
        let (bytes, downloaded) = match self.cache.read(&pin.checksum, false) {
            Ok(bytes) => (bytes, false),
            Err(err) if self.offline => {
                return Err(err.context(format!("offline artifact unavailable for {}", pin.id)));
            }
            Err(_) => (
                self.http
                    .get(transport::url(&r.url)?, r.size, true)
                    .with_context(|| format!("cannot download {}@{}", pin.id, pin.version))?,
                true,
            ),
        };
        ensure!(
            bytes.len() as u64 == r.size,
            "artifact size mismatch for {}",
            pin.id
        );
        ensure!(
            cache::digest(&bytes) == pin.checksum,
            "checksum mismatch for {}",
            pin.id
        );
        let project = Project::inspect_bytes(&bytes)?;
        let m = project.manifest();
        let p = &m.package;
        ensure!(
            p.id == pin.id
                && p.version == pin.version
                && p.kind == pin.kind
                && m.artifact_role.is_none()
                && m.schema == r.manifest_schema
                && m.dependencies == r.dependencies
                && p.runtime == r.runtime
                && r.capabilities
                    .as_ref()
                    .is_none_or(|caps| caps == &p.capabilities),
            "artifact manifest disagrees with registry for {}",
            pin.id
        );
        if downloaded {
            self.cache.put(&pin.checksum, &bytes, false)?;
        }
        Ok(project)
    }
}

#[derive(clap::Subcommand)]
pub enum Discovery {
    /// Search registry summaries
    Search {
        query: String,
        #[arg(long)]
        official: bool,
        #[arg(long="type",value_parser=["resource","bundle"])]
        kind: Option<String>,
    },
    /// Show package metadata, optionally for ID@version
    Info { package: String },
    /// List all published versions
    Versions { id: String },
}

fn distribution(id: &str, official: bool) -> &'static str {
    if official && (id.starts_with("forma.") || id.starts_with("formagame.")) {
        "Official"
    } else {
        "Community"
    }
}

pub(crate) fn selected(raw: Option<String>) -> Result<String> {
    crate::local::bindings::select(raw, None)
}
pub fn discover(command: Discovery, raw: Option<String>, offline: bool) -> Result<()> {
    let target = match &command {
        Discovery::Info { package } => Some(package.split('@').next().unwrap()),
        Discovery::Versions { id } => Some(id.as_str()),
        Discovery::Search { .. } => None,
    };
    if let Some(id) = target {
        package_id(id)?;
    }
    let mut registry = Registry::open(&crate::local::bindings::select(raw, target)?, offline)?;
    let trusted = registry.base.as_str() == OFFICIAL;
    match command {
        Discovery::Search {
            query,
            official,
            kind: filter,
        } => {
            let index: Index = registry.metadata("search.toml", |index: &Index| {
                ensure!(index.schema == 1, "unsupported search schema");
                let mut seen = BTreeSet::new();
                for p in &index.packages {
                    package_id(&p.id)?;
                    ensure!(
                        seen.insert(&p.id)
                            && clean(&p.name)
                            && clean(&p.description)
                            && kind(&p.kind)
                            && status(&p.status),
                        "invalid search summary"
                    );
                    if let Some(v) = &p.latest {
                        ensure!(Version::parse(v)?.pre.is_empty(), "expected stable latest");
                    }
                }
                Ok(())
            })?;
            let query = query.to_lowercase();
            for p in index.packages {
                let level = distribution(&p.id, trusted);
                if p.status == "suspended"
                    || official && level != "Official"
                    || filter.as_ref().is_some_and(|k| *k != p.kind)
                {
                    continue;
                }
                if [&p.id, &p.name, &p.description]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query))
                {
                    println!(
                        "{} {} {level} {} {}\n  {}",
                        p.id,
                        p.latest.as_deref().unwrap_or("-"),
                        p.kind,
                        p.status,
                        p.description
                    );
                }
            }
        }
        Discovery::Versions { id } => {
            let r = registry.record(&id, None)?;
            println!("{id} ({})", r.package.status);
            for v in r.versions() {
                println!(
                    "{v}{}",
                    if r.versions[&v.to_string()].yanked {
                        " (yanked)"
                    } else {
                        ""
                    }
                );
            }
        }
        Discovery::Info { package } => {
            let (id, requested) = package
                .split_once('@')
                .map_or((package.as_str(), None), |(id, v)| (id, Some(v)));
            let r = registry.record(id, None)?;
            let p = &r.package;
            let versions = r.versions();
            let latest = versions
                .iter()
                .find(|v| {
                    p.status != "suspended"
                        && v.pre.is_empty()
                        && !r.versions[&v.to_string()].yanked
                })
                .map(ToString::to_string);
            println!(
                "{} ({id}) · {} · {} · {}\n{}\nNamespace: {}\nRepository: {}\nLatest stable: {}",
                p.name,
                p.kind,
                distribution(id, trusted),
                p.status,
                p.description,
                p.namespace,
                p.repository,
                latest.as_deref().unwrap_or("-")
            );
            println!(
                "Versions: {}",
                versions
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            if let Some(s) = &p.license {
                println!("License: {s}");
            }
            if let Some(s) = &p.documentation {
                println!("Documentation: {s}");
            }
            if let Some(v) = requested.or(latest.as_deref()) {
                let Some(release) = r.versions.get(v) else {
                    bail!("unknown version")
                };
                println!(
                    "Version: {v}{}\nPublisher: {}\nSHA-256: {}",
                    if release.yanked { " (yanked)" } else { "" },
                    release.publisher,
                    release.sha256
                );
                if let Some(s) = &release.runtime {
                    println!("Runtime: {s}");
                }
                if let Some(caps) = &release.capabilities {
                    println!("Capabilities: {}", caps.join(", "));
                }
                for (dep, req) in &release.dependencies {
                    println!("  {dep} {req}");
                }
            }
        }
    }
    Ok(())
}
