//! Local package version editing. No Git or registry operations.
use crate::archive::Project;
use anyhow::{Context, Result, ensure};
use semver::Version;
use std::{io::Write, path::Path};
use toml_edit::DocumentMut;

pub fn run(root: &Path, change: Option<String>) -> Result<()> {
    let project = Project::load(root)?;
    let manifest = project.manifest();
    let current = Version::parse(&manifest.package.version)?;
    let Some(change) = change else {
        println!("{current}");
        return Ok(());
    };
    ensure!(
        manifest.artifact_role.is_none(),
        "edit the full package source"
    );
    let increment = |n: u64| n.checked_add(1).context("version component overflow");
    let next = match change.as_str() {
        "major" => Version::new(increment(current.major)?, 0, 0),
        "minor" => Version::new(current.major, increment(current.minor)?, 0),
        "patch" => Version::new(current.major, current.minor, increment(current.patch)?),
        exact => {
            Version::parse(exact).context("expected major, minor, patch or a complete version")?
        }
    };
    let path = root.join("package.toml");
    let original = project
        .entries()
        .find(|(n, _)| *n == "package.toml")
        .context("missing manifest")?
        .1;
    let mut doc = std::str::from_utf8(original)?.parse::<DocumentMut>()?;
    let value = doc["package"]["version"]
        .as_value_mut()
        .context("expected package.version")?;
    let decor = value.decor().clone();
    *value = toml_edit::Value::from(next.to_string());
    *value.decor_mut() = decor;
    let updated = doc.to_string();
    ensure!(updated.len() <= 256 * 1024, "manifest too large");
    crate::manifest::parse(updated.as_bytes())?;
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    tmp.write_all(updated.as_bytes())?;
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && crate::signing::read(&path, 256 * 1024)? == original,
        "manifest changed while editing"
    );
    tmp.as_file().set_permissions(meta.permissions())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    println!("{current} -> {next}");
    Ok(())
}
