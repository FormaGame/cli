//! Offline inspection and refresh of explicitly bound directory sources.
use super::*;
use std::path::PathBuf;

fn experience() -> Result<Experience> {
    let file = experience_file()?.context("missing experience manifest")?;
    Experience::parse(&read_experience(file)?)
}

fn graph_changes(owner: &str, old: &Requirements, new: &Requirements) -> Result<()> {
    for id in old.keys().chain(new.keys()) {
        let change = match (old.get(id), new.get(id)) {
            (None, Some(_)) => "added dependency",
            (Some(_), None) => "removed dependency",
            (Some(a), Some(b)) if a != b => "changed dependency range for",
            _ => continue,
        };
        anyhow::bail!(
            "[{owner}] {change} {id}. Restore the declaration to continue or stop dev, run forma install, then forma dev"
        );
    }
    Ok(())
}

pub(crate) fn sources() -> Result<BTreeMap<String, PathBuf>> {
    let exp = experience()?;
    let lock = read_lock()?;
    ensure!(
        lock.schema == 1,
        "unsupported lock. Review it before running forma install"
    );
    graph_changes("experience", &lock.roots, &exp.dependencies)?;
    for id in exp.sources.keys() {
        ensure!(
            lock.package.iter().any(|p| p.id == *id),
            "[{id}] new local source. Stop dev, run forma install, then forma dev"
        );
    }
    let mut dirs = BTreeMap::new();
    let root = std::env::current_dir()?.canonicalize()?;
    for pin in lock.package {
        ensure!(
            binding_matches(&exp, &pin)?,
            "source changed for {}. Restore its binding or stop dev, run forma install, then forma dev",
            pin.id
        );
        if pin.source == "path"
            && let Some(path) = exp.sources.get(&pin.id)
        {
            ensure!(
                *path == pin.origin,
                "source changed for {}. Restore its binding or stop dev, run forma install, then forma dev",
                pin.id
            );
            let path = Path::new(path);
            if path.is_dir() {
                let full = path.canonicalize()?;
                ensure!(!path.is_symlink(), "unsafe linked resource source");
                let here = &root;
                ensure!(
                    !here.starts_with(&full)
                        && !full.starts_with(here.join("resources"))
                        && !full.starts_with(here.join(".forma")),
                    "source overlaps installation"
                );
                dirs.insert(pin.id, full);
            }
        }
    }
    Ok(dirs)
}

fn verify_project(project: &Project, pin: &Pin, lock: &Lock) -> Result<()> {
    let m = project.manifest();
    ensure!(
        m.package.id == pin.id
            && m.package.version == pin.version
            && m.package.kind == pin.kind
            && m.dependencies.keys().eq(pin.dependencies.iter()),
        "package metadata differs from lock for {}",
        pin.id
    );
    for (dep, req) in &m.dependencies {
        let other = lock
            .package
            .iter()
            .find(|p| p.id == *dep)
            .context("missing dependency")?;
        ensure!(
            resolver::satisfies(req, &other.version)?,
            "dependency mismatch for {dep}"
        );
    }
    Ok(())
}

pub(crate) fn validate_manifest() -> Result<()> {
    experience().map(|_| ())
}

// A lock authorizes only the named resource directories. In particular an
// empty manifest must not hide leftovers from a missing or removed lock.
fn validate_layout(lock: &Lock) -> Result<()> {
    let root = Path::new("resources");
    ensure!(!root.is_symlink(), "unsafe resources directory");
    if !root.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_file() && entry.file_name() == ".DS_Store" {
            continue;
        }
        ensure!(
            lock.schema == 1,
            "resources exist without forma.lock. Restore the lock or back up unmanaged resources first"
        );
        ensure!(
            entry.file_type()?.is_dir()
                && lock
                    .package
                    .iter()
                    .any(|p| p.kind == "resource" && entry.file_name() == p.id.as_str()),
            "unmanaged entry in resources. Move it to a safe backup before retrying"
        );
    }
    Ok(())
}

pub(crate) fn inspect(mut visit: impl FnMut(&Project) -> Result<()>) -> Result<Option<usize>> {
    let active = Path::new(".forma/active");
    ensure!(
        !active.is_symlink() && !active.try_exists()?,
        "interrupted transaction. Run forma install for recovery"
    );
    let exp = experience()?;
    let lock = read_lock()?;
    validate_layout(&lock)?;
    if lock.schema == 0 && exp.dependencies.is_empty() {
        return Ok(None);
    }
    ensure!(
        lock.schema == 1,
        "missing forma.lock. Restore it or run forma install"
    );
    ensure!(
        lock.roots == exp.dependencies,
        "forma.lock roots differ from experience"
    );
    for pin in &lock.package {
        let id = &pin.id;
        let private = pin.source.starts_with("forma-api+");
        if private {
            crate::identity::api::validate_private_pin(pin)?;
            ensure!(
                exp.sources.is_empty()
                    && exp.unlisted.is_empty()
                    && exp.bindings.is_empty()
                    && exp.registry.is_none()
                    && exp.registries.is_empty()
                    && lock.package.iter().all(|p| p.source == pin.source),
                "mixed private and public bindings"
            );
        }
        if !private {
            ensure!(binding_matches(&exp, pin)?, "source changed for {id}");
        }
        if pin.kind == "resource" {
            let installed = Path::new("resources").join(id);
            let project = transaction::verify_installed(pin, &installed).with_context(|| {
                format!("missing or modified {id}. Inspect forma repair --dry-run")
            })?;
            verify_project(&project, pin, &lock)?;
            let role = project
                .manifest()
                .artifact_role
                .as_deref()
                .unwrap_or("full");
            if private {
                ensure!(
                    pin.source.split_once('#').map(|v| v.1) == Some(role),
                    "private role mismatch"
                );
            } else {
                ensure!(role == "full", "expected full package");
            }
            visit(&project)?;
        }
        if matches!(pin.source.as_str(), "path" | "local:packages") {
            let src = load(&pin.origin)?;
            verify_project(&src, pin, &lock)?;
            ensure!(
                src.checksum()? == pin.checksum,
                "changed local source {id}. Refresh it with forma add or dev"
            );
        }
    }
    Ok(Some(lock.package.len()))
}

pub(super) fn binding_matches(exp: &Experience, pin: &Pin) -> Result<bool> {
    let id = &pin.id;
    if let Some(path) = exp.sources.get(id) {
        return Ok(pin.source == "path" && *path == pin.origin);
    }
    if let Some(a) = exp.unlisted.get(id) {
        return Ok(pin.source == "unlisted" && a.url == pin.origin && a.sha256 == pin.checksum);
    }
    if let Some(base) = exp.root(id)? {
        return Ok(pin.source.starts_with("registry:")
            && pin.source.split_once('@').map(|(_, url)| url)
                == Some(registry::base(base)?.as_str()));
    }
    Ok(pin.source == "local:packages"
        && Path::new(&pin.origin).parent() == Some(Path::new("packages")))
}

/// Refresh only bytes. Graph or version edits require a deliberate add/install.
pub(crate) fn refresh(
    expected: &BTreeMap<String, PathBuf>,
    mut validate: impl FnMut(&Project) -> Result<()>,
    confirm: impl FnOnce(&[String], &Lock) -> Result<()>,
) -> Result<Vec<String>> {
    let _guard = transaction::begin()?;
    let dirs = sources()?;
    ensure!(
        &dirs == expected,
        "development sources changed. Restart forma dev"
    );
    let mut lock = read_lock()?;
    validate_layout(&lock)?;
    let mut previous_manifests = BTreeMap::new();
    for pin in &lock.package {
        if pin.kind == "resource" {
            let path = Path::new("resources").join(&pin.id);
            let installed = transaction::verify_installed(pin, &path).with_context(|| {
                format!(
                    "missing or modified {}. Review forma repair --dry-run",
                    pin.id
                )
            })?;
            if expected.contains_key(&pin.id) {
                previous_manifests.insert(
                    pin.id.clone(),
                    (
                        installed.manifest().dependencies.clone(),
                        installed.manifest().package.capabilities.clone(),
                        crate::cache::digest(
                            installed
                                .entries()
                                .find(|(n, _)| *n == "package.toml")
                                .unwrap()
                                .1,
                        ),
                    ),
                );
            }
        }
    }
    let mut tx = transaction::Stage::new()?;
    let mut changed = vec![];
    for (id, path) in dirs {
        let project = Project::load(&path)?;
        let i = lock
            .package
            .iter()
            .position(|p| p.id == id)
            .context("missing pin")?;
        let previous = &lock.package[i];
        let next = from_project(&project, &previous.origin, "path")?.pin;
        ensure!(
            next.version == previous.version,
            "[{id}] version changed from {} to {}. Stop dev, review dependency ranges, run forma install, then forma dev",
            previous.version,
            next.version
        );
        if let Some((deps, caps, meta)) = previous_manifests.get(&id) {
            let manifest = project.manifest();
            graph_changes(&id, deps, &manifest.dependencies)?;
            let requested = &manifest.package.capabilities;
            if requested.iter().any(|c| !caps.contains(c)) {
                anyhow::bail!(
                    "[{id}] new permissions requested. Review capabilities, stop dev, run forma install and restart forma dev for native approval"
                );
            }
            if next.checksum != previous.checksum
                && project
                    .entries()
                    .any(|(n, b)| n == "package.toml" && crate::cache::digest(b) != *meta)
            {
                eprintln!("[{id}] Resource metadata changed");
            }
        }
        verify_project(&project, previous, &lock).with_context(|| {
            format!("[{id}] package graph changed. Stop dev, run forma install, then forma dev")
        })?;
        if next.checksum == previous.checksum {
            continue;
        }
        validate(&project).map_err(|e| anyhow::anyhow!("[{id}] {e}"))?;
        if next.kind == "resource" {
            tx.install(&next, Some(previous), &project)?;
        }
        lock.package[i] = next;
        changed.push(id);
    }
    if !changed.is_empty() {
        let text = toml::to_string_pretty(&lock)?;
        ensure!(text.len() as u64 <= LOCK_LIMIT, "lockfile exceeds 16 MiB");
        tx.write(LOCK, &text)?;
        tx.confirm(false, || confirm(&changed, &lock))?;
    }
    Ok(changed)
}

#[cfg(windows)]
pub(crate) fn snapshot() -> Result<(String, BTreeMap<String, String>)> {
    let _guard = transaction::begin()?;
    let lock = read_lock()?;
    let mut resources = BTreeMap::new();
    for pin in lock.package {
        if pin.kind == "resource" {
            transaction::verify_installed(&pin, &Path::new("resources").join(&pin.id))?;
            resources.insert(pin.id, pin.checksum);
        }
    }
    Ok((lock_digest()?, resources))
}
pub(crate) fn lock_digest() -> Result<String> {
    Ok(crate::cache::digest(&crate::signing::read(
        Path::new(LOCK),
        LOCK_LIMIT,
    )?))
}
