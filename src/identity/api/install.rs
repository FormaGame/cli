use super::{Client, Role};
use crate::{
    archive::Project,
    cache, package_id,
    resolver::{self, Candidate, Lock, Pin, Requirements},
    signing,
};
use anyhow::{Context, Result, ensure};
use semver::{Version, VersionReq};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    schema: u32,
    id: String,
    organization: String,
    role: String,
    kind: String,
    visibility: String,
    versions: BTreeMap<String, Release>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    sha256: String,
    size: u64,
    dependencies: Requirements,
    yanked: bool,
}

impl Client {
    fn authenticate_artifact(&self, project: &Project, bytes: &[u8]) -> Result<()> {
        let m = project.manifest();
        let role = m.artifact_role.as_deref().unwrap_or("full");
        // Trust is configured out of band. Neither downloaded metadata nor the
        // package can nominate a verification key.
        let namespace = package_id(&m.package.id)?;
        let trust = std::env::var_os("FORMA_API_TRUST_DIR")
            .map(std::path::PathBuf::from)
            .context("set FORMA_API_TRUST_DIR to a trusted directory of publisher public keys")?;
        ensure!(
            trust.is_absolute() && trust.symlink_metadata()?.is_dir(),
            "expected absolute trusted key directory"
        );
        let public = signing::read(&trust.join(format!("{namespace}.pub")), 32)
            .with_context(|| format!("missing or invalid trusted key for {namespace}"))?;
        ensure!(public.len() == 32, "expected 32-byte Ed25519 public key");
        let sig: signing::Signature = self
            .get(&format!(
                "signatures/{}/{}/{role}",
                m.package.id, m.package.version
            ))
            .context("missing or invalid package signature")?;
        sig.verify(&public, project, bytes)
    }

    pub(super) fn upload(&self, path: &Path) -> Result<()> {
        let bytes = signing::read(path, cache::ARCHIVE)?;
        let project = Project::inspect_bytes(&bytes)?;
        project.check_distribution_secrets()?;
        self.authenticate_artifact(&project, &bytes)?;
        let m = project.manifest();
        let role = m.artifact_role.as_deref().unwrap_or("full");
        let path = format!("artifacts/{}/{}/{role}", m.package.id, m.package.version);
        self.exchange("PUT", &path, 1024, Some(&bytes))?;
        println!(
            "Stored {}@{} {role} SHA-256 {}",
            m.package.id,
            m.package.version,
            cache::digest(&bytes)
        );
        Ok(())
    }

    fn releases(&self, id: &str, role: Role) -> Result<Record> {
        let org = package_id(id)?;
        let name = role.name();
        let record: Record = self.get(&format!("packages/{id}/{name}"))?;
        ensure!(
            record.schema == 1
                && record.id == id
                && record.organization == org
                && record.role == name
                && record.visibility == "private"
                && matches!(record.kind.as_str(), "resource" | "bundle")
                && record.versions.len() <= 2048,
            "wrong private registry metadata"
        );
        for (version, r) in &record.versions {
            ensure!(
                version.len() <= 96
                    && Version::parse(version)?.to_string() == *version
                    && cache::valid(&r.sha256)
                    && (1..=cache::ARCHIVE).contains(&r.size)
                    && r.dependencies.len() <= 256,
                "invalid private release"
            );
            for (dep, req) in &r.dependencies {
                package_id(dep)?;
                ensure!(dep != id, "self dependency");
                VersionReq::parse(req)?;
            }
        }
        Ok(record)
    }

    pub(super) fn info(&self, id: &str, role: Role) -> Result<()> {
        let record = self.releases(id, role)?;
        println!("{}  private  {}  {}", record.id, record.kind, record.role);
        for (v, r) in record.versions {
            println!(
                "{v}  {} bytes  {}{}",
                r.size,
                r.sha256,
                if r.yanked { " (yanked)" } else { "" }
            );
        }
        Ok(())
    }

    pub(super) fn install(
        &self,
        spec: &str,
        dest: &Path,
        role: Role,
        locked: Option<&Path>,
        includes: Option<&[String]>,
    ) -> Result<()> {
        let (id, req) = resolver::request(spec)?;
        ensure!(
            matches!(dest.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
            "install requires a new destination"
        );
        let source = format!("forma-api+{}#{}", self.base, role.name());
        let old: Option<Lock> = locked
            .map(|path| -> Result<_> {
                let lock: Lock = toml::from_str(&crate::local::lock_text(path)?)
                    .map_err(|_| anyhow::anyhow!("invalid lockfile"))?;
                lock.validate()?;
                ensure!(
                    lock.package.iter().all(|p| p.source == source),
                    "locked registry or artifact role changed"
                );
                Ok(lock)
            })
            .transpose()?;
        let mut metadata = BTreeMap::new();
        let mut budget = 32_768usize;
        let lock = resolver::resolve(
            Requirements::from([(id.to_owned(), req)]),
            &mut Default::default(),
            &[],
            |dep| {
                ensure!(metadata.len() < 512, "too many private package records");
                ensure!(
                    includes.is_none_or(|ids| ids.iter().any(|id| id == dep)),
                    "dependency outside marketplace entitlement"
                );
                let record = self.releases(dep, role)?;
                let mut choices = vec![];
                for (v, r) in &record.versions {
                    if r.yanked {
                        continue;
                    }
                    let pin = Pin {
                        id: dep.into(),
                        version: v.clone(),
                        kind: record.kind.clone(),
                        source: source.clone(),
                        origin: self.base.join(&route(dep, v, role))?.to_string(),
                        checksum: r.sha256.clone(),
                        dependencies: r.dependencies.keys().cloned().collect(),
                    };
                    if old.as_ref().is_none_or(|l| l.package.contains(&pin)) {
                        choices.push(Candidate {
                            version: Version::parse(v)?,
                            pin,
                            requires: r.dependencies.clone(),
                        });
                    }
                    budget = budget
                        .checked_sub(1 + r.dependencies.len())
                        .context("private graph exceeds limits")?;
                }
                metadata.insert(dep.to_owned(), record);
                Ok(choices)
            },
        )?;
        ensure!(old.as_ref().is_none_or(|l| *l == lock), "lockfile mismatch");
        let parent = dest
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let stage = tempfile::Builder::new()
            .prefix(".forma-private-")
            .tempdir_in(parent)?;
        let resources = stage.path().join("resources");
        fs::create_dir(&resources)?;
        let mut remaining = 512 * 1024 * 1024u64;
        for pin in &lock.package {
            let r = &metadata[&pin.id].versions[&pin.version];
            remaining = remaining
                .checked_sub(r.size)
                .context("private install too large")?;
            let bytes = self.request("GET", &route(&pin.id, &pin.version, role), r.size)?;
            ensure!(
                bytes.len() as u64 == r.size && cache::digest(&bytes) == pin.checksum,
                "private artifact integrity failure"
            );
            let project = Project::inspect_bytes(&bytes)?;
            project.check_distribution_secrets()?;
            let m = project.manifest();
            ensure!(
                m.package.id == pin.id
                    && m.package.version == pin.version
                    && m.package.kind == pin.kind
                    && m.artifact_role.as_deref().unwrap_or("full") == role.name()
                    && m.dependencies == r.dependencies,
                "private artifact identity, role or dependency mismatch"
            );
            self.authenticate_artifact(&project, &bytes)?;
            if pin.kind == "resource" {
                project.stage(&resources.join(&pin.id))?;
            }
        }
        fs::write(
            stage.path().join("forma.lock"),
            toml::to_string_pretty(&lock)?,
        )?;
        #[derive(serde::Serialize)]
        struct Experience<'a> {
            schema: u32,
            dependencies: &'a Requirements,
        }
        fs::write(
            stage.path().join("experience.toml"),
            toml::to_string_pretty(&Experience {
                schema: 1,
                dependencies: &lock.roots,
            })?,
        )?;
        fs::rename(stage.path(), dest)?;
        println!(
            "Installed {} private packages for {}",
            lock.package.len(),
            role.name()
        );
        Ok(())
    }
}
pub(crate) fn validate_private_pin(pin: &Pin) -> Result<()> {
    let (base, role) = pin
        .source
        .strip_prefix("forma-api+")
        .and_then(|s| s.split_once('#'))
        .context("invalid private source")?;
    let origin = base
        .strip_suffix("/v1/")
        .context("invalid private registry base")?;
    let normalized = super::endpoint(origin)?;
    let role: Role = clap::ValueEnum::from_str(role, false)
        .map_err(|_| anyhow::anyhow!("invalid private role"))?;
    ensure!(
        normalized.as_str() == base
            && normalized
                .join(&route(&pin.id, &pin.version, role))?
                .as_str()
                == pin.origin,
        "private artifact origin or role mismatch"
    );
    Ok(())
}
fn route(id: &str, version: &str, role: Role) -> String {
    format!("artifacts/{id}/{version}/{}", role.name())
}
