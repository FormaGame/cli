//! Experience-owned bindings and transactional installation.
pub mod bindings;
pub(crate) mod development;
mod unlisted;
use crate::{
    archive::Project,
    package_id,
    registry::{self, ArtifactProvider, Registry, RegistryProvider},
    resolver::{self, Candidate, Catalog, Lock, Pin, Requirements},
    transaction,
};
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Deserialize;
use std::{collections::BTreeMap, fs, io::Write, path::Path};
use toml_edit::{DocumentMut, Item, Table, value};

const EXPERIENCE: &str = "experience.toml";
pub(crate) const LOCK_LIMIT: u64 = 16 * 1024 * 1024;
const EXP_LIMIT: u64 = 2 * 1024 * 1024;
fn read_experience(file: &str) -> Result<String> {
    Ok(String::from_utf8(
        crate::signing::read(Path::new(file), EXP_LIMIT)
            .context("expected regular experience manifest up to 2 MiB")?,
    )?)
}
pub(crate) fn lock_text(path: &Path) -> Result<String> {
    Ok(String::from_utf8(
        crate::signing::read(path, LOCK_LIMIT).context("expected regular lockfile up to 16 MiB")?,
    )?)
}
const LOCK: &str = "forma.lock";

pub(crate) fn experience_file() -> Result<Option<&'static str>> {
    let mut found = None;
    for file in ["forma.toml", EXPERIENCE] {
        match fs::symlink_metadata(file) {
            Ok(meta) => {
                ensure!(meta.is_file(), "expected regular {file}");
                ensure!(
                    found.is_none(),
                    "ambiguous experience: both forma.toml and experience.toml exist"
                );
                found = Some(file);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(found)
}
pub enum Edit {
    Add(String),
    Unlisted(String, String),
    Remove(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Experience {
    schema: u32,
    registry: Option<String>,
    #[serde(default)]
    registries: Requirements,
    #[serde(default)]
    bindings: Requirements,
    #[serde(default)]
    dependencies: Requirements,
    #[serde(default)]
    sources: Requirements,
    #[serde(default, deserialize_with = "unlisted::read_entries")]
    unlisted: BTreeMap<String, unlisted::Archive>,
}

#[derive(Default)]
pub struct Options {
    pub repair: bool,
    pub locked: bool,
    pub offline: bool,
    pub registry: Option<String>,
    pub update: bool,
    pub target: Option<String>,
    pub dry_run: bool,
    pub outdated: bool,
}

pub fn init(registry: Option<&str>) -> Result<()> {
    ensure!(experience_file()?.is_none(), "experience already exists");
    let mut doc = "schema = 1\n\n[dependencies]\n\n[sources]\n".parse::<DocumentMut>()?;
    if let Some(raw) = registry {
        doc["registry"] = value(registry::base(raw)?.as_str());
    }
    fs::File::create_new(EXPERIENCE)?.write_all(doc.to_string().as_bytes())?;
    println!("Created {EXPERIENCE}");
    Ok(())
}

fn local_path(origin: &str) -> Result<&Path> {
    ensure!(
        !origin.trim().is_empty()
            && origin.trim() == origin
            && (!origin.contains(':')
                || (cfg!(windows)
                    && Path::new(origin).is_absolute()
                    && !origin.get(2..).unwrap_or(":").contains(':')))
            && !origin.contains("://")
            && !origin.starts_with("//")
            && !origin.starts_with("\\\\")
            && !origin.chars().any(char::is_control),
        "expected a local path"
    );
    Ok(Path::new(origin))
}
// Lexical only. Never resolve a parent, drive, link or UNC path into the
// portable server root. Backslashes are ordinary filename bytes on Unix.
pub(crate) fn package_origin(raw: &str) -> Result<String> {
    let portable = raw.replace(std::path::MAIN_SEPARATOR, "/");
    let mut relative = portable.as_str();
    while let Some(rest) = relative.strip_prefix("./") {
        relative = rest.trim_start_matches('/');
    }
    if !relative.starts_with("packages/") {
        return Ok(raw.to_owned());
    }
    let mut parts = Vec::new();
    for part in relative.split('/') {
        match part {
            "." | "" => continue,
            ".." => anyhow::bail!("parent traversal in packages/ source"),
            _ => parts.push(part),
        }
    }
    ensure!(parts.len() > 1, "expected source below packages/");
    Ok(parts.join("/"))
}

fn check_package_source(origin: &str) -> Result<()> {
    let normalized = package_origin(origin)?;
    if normalized.starts_with("packages/") {
        let mut path = std::path::PathBuf::new();
        for part in normalized.split('/') {
            ensure!(!part.contains(':'), "expected relative package location");
            path.push(part);
            ensure!(
                crate::developer::sdk::store::safe(&path)?,
                "missing local source {origin}"
            );
        }
    }
    Ok(())
}
fn load(origin: &str) -> Result<Project> {
    let path = local_path(origin)?;
    check_package_source(origin)?;
    let meta = path
        .symlink_metadata()
        .with_context(|| format!("missing local source {origin}"))?;
    if meta.is_dir() {
        Project::load(path)
    } else {
        ensure!(
            meta.is_file() && origin.ends_with(".forma"),
            "expected a project or .forma archive"
        );
        Project::inspect(path)
    }
    .with_context(|| format!("invalid source {origin}"))
}

fn candidate(origin: &str, source: &str) -> Result<Candidate> {
    from_project(&load(origin)?, origin, source)
}
pub(crate) fn from_project(project: &Project, origin: &str, source: &str) -> Result<Candidate> {
    ensure!(
        project.manifest().artifact_role.is_none(),
        "expected full package source"
    );
    let m = project.manifest();
    let p = &m.package;
    let pin = Pin {
        id: p.id.clone(),
        version: p.version.clone(),
        kind: p.kind.clone(),
        source: source.into(),
        origin: origin.into(),
        checksum: project.checksum()?,
        dependencies: m.dependencies.keys().cloned().collect(),
    };
    Ok(Candidate {
        version: Version::parse(&pin.version)?,
        pin,
        requires: m.dependencies.clone(),
    })
}

fn catalog(exp: &Experience) -> Result<Catalog> {
    let mut results = Catalog::new();
    for id in exp.sources.keys() {
        package_id(id)?;
    }
    if exp.dependencies.is_empty() || exp.registry.is_some() {
        return Ok(results);
    }
    let dir = Path::new("packages");
    if dir.try_exists()? {
        ensure!(
            dir.symlink_metadata()?.is_dir(),
            "expected a local packages directory"
        );
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() && path.join("package.toml").exists()
                || path.extension().is_some_and(|e| e == "forma")
            {
                let c = candidate(
                    &path
                        .to_str()
                        .context("invalid package path")?
                        .replace(std::path::MAIN_SEPARATOR, "/"),
                    "local:packages",
                )?;
                if !exp.sources.contains_key(&c.pin.id)
                    && !exp.unlisted.contains_key(&c.pin.id)
                    && exp.binding(&c.pin.id).is_none()
                {
                    results.entry(c.pin.id.clone()).or_default().push(c);
                }
            }
        }
    }
    Ok(results)
}

fn edit_manifest(doc: &mut DocumentMut, edit: Edit, offline: bool) -> Result<Option<String>> {
    for key in ["sources", "dependencies"] {
        if !doc.contains_key(key) {
            doc[key] = Item::Table(Table::new());
        }
        ensure!(doc[key].is_table_like(), "expected [{key}]");
    }
    match edit {
        Edit::Unlisted(raw, sha256) => {
            let archive = unlisted::Archive {
                url: crate::transport::url(&raw)?.to_string(),
                sha256,
            };
            let project = archive.project(offline)?;
            let p = &project.manifest().package;
            if !doc.contains_key("unlisted") {
                doc["unlisted"] = Item::Table(Table::new());
            }
            let mut table = toml_edit::InlineTable::new();
            table.insert("url", archive.url.into());
            table.insert("sha256", archive.sha256.into());
            doc["unlisted"][&p.id] = value(table);
            doc["dependencies"][&p.id] = value(format!("={}", p.version));
            eprintln!(
                "Unlisted {}@{} verified against the supplied digest",
                p.id, p.version
            );
        }
        Edit::Remove(id) => {
            package_id(&id)?;
            ensure!(
                doc["dependencies"]
                    .as_table_like_mut()
                    .unwrap()
                    .remove(&id)
                    .is_some(),
                "{id} is not a direct dependency"
            );
        }
        Edit::Add(spec) => {
            if spec.contains(['/', '\\'])
                || (crate::package_id(spec.split('@').next().unwrap()).is_err()
                    && Path::new(&spec).exists())
            {
                local_path(&spec)?;
                let spec = package_origin(&spec)?;
                let c = candidate(&spec, "path")?;
                let id = c.pin.id;
                doc["sources"][&id] = value(&spec);
                doc["dependencies"][&id] = value(format!("={}", c.pin.version));
                return Ok(Some(id));
            }
            let (id, req) = resolver::request(&spec)?;
            doc["dependencies"][id] = value(req);
        }
    }
    Ok(None)
}

fn read_lock() -> Result<Lock> {
    ensure!(!Path::new(LOCK).is_symlink(), "expected regular forma.lock");
    if !Path::new(LOCK).try_exists()? {
        return Ok(Lock::default());
    }
    ensure!(
        fs::symlink_metadata(LOCK)?.is_file(),
        "expected regular forma.lock"
    );
    let lock: Lock = toml::from_str(&lock_text(Path::new(LOCK))?)
        .map_err(|_| anyhow::anyhow!("invalid forma.lock"))?;
    lock.validate()?;
    Ok(lock)
}

pub fn tree() -> Result<()> {
    let _guard = transaction::begin()?;
    let lock = read_lock()?;
    ensure!(lock.schema == 1, "run forma install first");
    for p in lock.package {
        let direct = if lock.roots.contains_key(&p.id) {
            " [direct]"
        } else {
            ""
        };
        let edges = if p.dependencies.is_empty() {
            String::new()
        } else {
            format!(" -> {}", p.dependencies.join(", "))
        };
        println!("{}@{}{direct}{edges}", p.id, p.version);
    }
    Ok(())
}

fn report(old: &Lock, next: &Lock, available: &Catalog, outdated: bool) {
    if outdated {
        println!("Package  Current  Compatible  Latest");
    }
    for pin in &next.package {
        let current = old
            .package
            .iter()
            .find(|p| p.id == pin.id)
            .map_or("-", |p| p.version.as_str());
        if outdated {
            let latest = available[&pin.id]
                .iter()
                .filter(|c| c.version.pre.is_empty())
                .map(|c| &c.version)
                .max()
                .map_or("-".to_owned(), ToString::to_string);
            println!("{}  {current}  {}  {latest}", pin.id, pin.version);
        } else if current != pin.version {
            println!("{} {current} -> {}", pin.id, pin.version);
        }
    }
    for p in &old.package {
        if !next.package.iter().any(|n| n.id == p.id) {
            println!("Remove {} {}", p.id, p.version);
        }
    }
}

pub fn apply(edit: Option<Edit>, opts: Options) -> Result<()> {
    let _guard = if opts.repair && opts.dry_run {
        ensure!(
            !Path::new(".forma/active").try_exists()?,
            "interrupted installation. Run forma install to recover before previewing repair"
        );
        None
    } else {
        Some(transaction::begin()?)
    };
    let experience = experience_file()?.context("run forma init first")?;
    let original = read_experience(experience)?;
    let edit_requested = edit.is_some() || opts.registry.is_some();
    let removal = match &edit {
        Some(Edit::Remove(id)) => Some(id.clone()),
        _ => None,
    };
    let mut doc = original
        .parse::<DocumentMut>()
        .map_err(|_| anyhow::anyhow!("invalid {experience}"))?;
    let configured = Experience::parse(&original)?;
    if let Some(raw) = &opts.registry
        && configured.registries.contains_key(raw)
    {
        let Some(Edit::Add(spec)) = &edit else {
            anyhow::bail!("use named registries with add or registry bind")
        };
        let (id, _) = resolver::request(spec)?;
        ensure!(
            configured.binding(id).is_none_or(|name| name == raw)
                && !configured.sources.contains_key(id),
            "conflicting package binding"
        );
        if configured.binding(id).is_none() {
            bindings::bind(&mut doc, id, raw)?;
        }
    } else if let Some(raw) = &opts.registry {
        let url = registry::base(raw)?;
        if let Some(Edit::Add(spec)) = &edit
            && let Ok((id, _)) = resolver::request(spec)
        {
            ensure!(
                !configured.sources.contains_key(id) && !configured.unlisted.contains_key(id),
                "conflicting source binding"
            );
            if let Some(binding) = configured.binding(id) {
                ensure!(
                    registry::base(configured.alias(binding)?)? == url,
                    "conflicting registry binding"
                );
            }
        }
        if let Some(existing) = doc.get("registry") {
            ensure!(
                registry::base(existing.as_str().context("invalid registry")?)? == url,
                "registry conflicts with {experience}"
            );
        } else {
            ensure!(
                !opts.locked && !opts.update,
                "configure registry in {experience} first"
            );
            doc["registry"] = value(url.as_str());
        }
    }
    // Only a first, explicit ID request can opt a blank experience into the
    // official source. Existing local or private projects never fall through.
    if opts.registry.is_none()
        && let Some(Edit::Add(spec)) = &edit
        && resolver::request(spec).is_ok()
        && configured.registry.is_none()
        && configured.dependencies.is_empty()
        && configured.sources.is_empty()
        && configured.unlisted.is_empty()
        && configured.registries.is_empty()
        && configured.bindings.is_empty()
        && !Path::new("packages").try_exists()?
        && !Path::new("packages").is_symlink()
        && !Path::new(LOCK).try_exists()?
    {
        doc["registry"] = value(registry::OFFICIAL);
    }
    let latest = match &edit {
        Some(Edit::Add(s)) => s.strip_suffix("@latest").map(str::to_owned),
        _ => None,
    };
    let refresh = if let Some(e) = edit {
        edit_manifest(&mut doc, e, opts.offline)?
    } else {
        None
    };
    let mut exp = Experience::parse(&doc.to_string())?;
    let old = read_lock()?;
    ensure!(
        !opts.locked || old.schema == 1,
        "--locked requires forma.lock"
    );
    if let Some(target) = &opts.target {
        package_id(target)?;
        ensure!(
            old.package.iter().any(|p| p.id == *target),
            "package is not installed"
        );
    }
    ensure!(
        !old.package
            .iter()
            .any(|p| p.source.starts_with("forma-api+")),
        "private experience requires authenticated API replay to a new destination"
    );
    for pin in &old.package {
        if exp.dependencies.contains_key(&pin.id) && refresh.as_ref() != Some(&pin.id) {
            ensure!(
                development::binding_matches(&exp, pin)?,
                "source changed for {}",
                pin.id
            );
        }
    }
    let mut available = catalog(&exp)?;
    let mut remote = BTreeMap::<String, Registry>::new();
    let preferences: Vec<_> = old
        .package
        .iter()
        .filter(|p| {
            latest.as_ref() != Some(&p.id)
                && (!opts.update || opts.target.as_ref().is_some_and(|id| id != &p.id))
        })
        .cloned()
        .collect();
    let next = resolver::resolve(
        std::mem::take(&mut exp.dependencies),
        &mut available,
        &preferences,
        |id| {
            if let Some(archive) = exp.unlisted.get(id) {
                if let Some(prev) = old.package.iter().find(|p| p.id == id) {
                    ensure!(
                        prev.source == "unlisted"
                            && prev.origin == archive.url
                            && prev.checksum == archive.sha256,
                        "source changed for {id}"
                    );
                }
                let project = archive.project(opts.offline)?;
                ensure!(
                    project.manifest().package.id == id,
                    "unlisted archive identity mismatch"
                );
                return Ok(vec![from_project(&project, &archive.url, "unlisted")?]);
            }
            if let Some(path) = exp.sources.get(id) {
                let c = candidate(path, "path")?;
                ensure!(
                    c.pin.id == id,
                    "source {path} declares {}, expected {id}",
                    c.pin.id
                );
                return Ok(vec![c]);
            }
            let Some(raw) = exp.root(id)? else {
                return Ok(vec![]);
            };
            let prev = old.package.iter().find(|p| p.id == id);
            if let Some(prev) = prev {
                ensure!(
                    prev.source.starts_with("registry:")
                        && prev.source.split_once('@').map(|(_, url)| url)
                            == Some(registry::base(raw)?.as_str()),
                    "source changed for {id}"
                );
            }
            if !remote.contains_key(raw) {
                let mut provider = Registry::open(raw, opts.offline)?;
                provider.restrict_yank_reuse(opts.locked);
                remote.insert(raw.into(), provider);
            }
            remote
                .get_mut(raw)
                .context("unknown registry")?
                .candidates(id, prev)
        },
    )?;
    ensure!(
        !opts.locked || old == next,
        "installation requires changes to forma.lock"
    );
    for pin in &next.package {
        if let Some(prev) = old.package.iter().find(|p| p.id == pin.id) {
            let explicit = refresh.as_ref() == Some(&pin.id);
            let version_change = pin.source != "path" && prev.version != pin.version;
            ensure!(
                (explicit && matches!(prev.source.as_str(), "path" | "local:packages"))
                    || (prev.source == pin.source && (prev.origin == pin.origin || version_change)),
                "source changed for {}",
                pin.id
            );
            if prev.version == pin.version {
                ensure!(
                    prev.checksum == pin.checksum || (explicit && Path::new(&pin.origin).is_dir()),
                    "checksum mismatch for {}",
                    pin.id
                );
            }
        }
    }
    if opts.update {
        report(&old, &next, &available, opts.outdated);
        if opts.dry_run || opts.outdated {
            return Ok(());
        }
    }
    if let Some(id) = removal
        && !next.package.iter().any(|p| p.id == id)
    {
        doc["sources"].as_table_like_mut().unwrap().remove(&id);
        if let Some(entries) = doc.get_mut("unlisted").and_then(Item::as_table_like_mut) {
            entries.remove(&id);
        }
    }
    let mut repairs = std::collections::BTreeSet::new();
    if opts.repair {
        ensure!(
            !Path::new("resources").is_symlink(),
            "unsafe resources directory"
        );
        for pin in &next.package {
            if pin.kind == "resource" {
                let path = Path::new("resources").join(&pin.id);
                if let Err(reason) = transaction::verify_installed(pin, &path) {
                    println!("Restore {} from locked source ({reason})", pin.id);
                    repairs.insert(pin.id.clone());
                }
            }
        }
        if repairs.is_empty() {
            println!("All locked resources intact");
        }
        if opts.dry_run || repairs.is_empty() {
            return Ok(());
        }
    }
    let updated = doc.to_string();
    ensure!(
        updated.len() as u64 <= EXP_LIMIT,
        "experience exceeds 2 MiB"
    );
    let mut tx = transaction::Stage::new()?;
    if edit_requested && original != updated {
        tx.write(experience, &updated)?;
    }
    if old != next {
        let text = toml::to_string_pretty(&next)?;
        ensure!(text.len() as u64 <= LOCK_LIMIT, "lockfile exceeds 16 MiB");
        tx.write(LOCK, &text)?;
    }
    for pin in &old.package {
        if pin.kind == "resource"
            && !next
                .package
                .iter()
                .any(|p| p.id == pin.id && p.kind == "resource")
        {
            tx.remove_resource(pin)?;
        }
    }
    for pin in &next.package {
        let project = if pin.source == "unlisted" {
            exp.unlisted[&pin.id].project(opts.offline)?
        } else if pin.source.starts_with("registry:") {
            remote
                .get(exp.root(&pin.id)?.context("missing registry binding")?)
                .context("registry unavailable")?
                .project(pin)?
        } else {
            load(&pin.origin)?
        };
        ensure!(
            project.checksum()? == pin.checksum,
            "source changed during install"
        );
        if pin.kind == "bundle" {
            continue;
        }
        let previous = old
            .package
            .iter()
            .find(|p| p.id == pin.id && p.kind == "resource");
        if repairs.contains(&pin.id) {
            tx.repair(pin, &project)?;
        } else {
            tx.install(pin, previous, &project)?;
        }
    }
    tx.finish(opts.repair)?;
    println!("Resolved {} packages", next.package.len());
    Ok(())
}
