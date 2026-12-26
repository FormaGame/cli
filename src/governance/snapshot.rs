use super::Change;
use crate::{identity::namespace::Record, namespace, package_id, registry};
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Write},
    path::Path,
};
use walkdir::WalkDir;

pub(super) type Files = BTreeMap<String, String>;

pub fn read(path: &Path, limit: usize) -> Result<String> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit as u64,
        "expected bounded regular file"
    );
    let mut text = String::new();
    fs::File::open(path)?
        .take(limit as u64 + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() <= limit, "oversized registry file");
    Ok(text)
}
fn safe(path: &str) -> Result<()> {
    ensure!(
        path.len() <= 512
            && path.split('/').all(|s| !matches!(s, "" | "." | "..")
                && !s.ends_with([' ', '.'])
                && !crate::reserved_file(s)
                && !s.contains(['\\', ':'])
                && !s.chars().any(char::is_control)),
        "unsafe snapshot path"
    );
    Ok(())
}
pub fn load(dir: &Path) -> Result<Files> {
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "expected a snapshot directory"
    );
    let mut files = Files::new();
    let mut seen = BTreeSet::new();
    let mut remaining = 16 * 1024 * 1024;
    for entry in WalkDir::new(dir).follow_root_links(false).min_depth(1) {
        let entry = entry?;
        let name = entry
            .path()
            .strip_prefix(dir)?
            .to_str()
            .context("invalid path encoding")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        safe(&name)?;
        ensure!(
            seen.len() < 8192 && seen.insert(name.to_lowercase()),
            "snapshot too large or case collision"
        );
        if entry.file_type().is_dir() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                entry.metadata()?.permissions().mode() & 0o111 == 0,
                "executable snapshot entries prohibited"
            );
        }
        // Finder creates these in browsed fixture folders. Never export them.
        if entry.file_type().is_file() && entry.file_name() == ".DS_Store" {
            continue;
        }
        let text = read(entry.path(), remaining.min(crate::cache::META as usize))?;
        remaining -= text.len();
        files.insert(name, text);
    }
    Ok(files)
}
pub fn config(files: &Files) -> Result<Vec<String>> {
    registry::reserved(
        files
            .get("registry.toml")
            .context("missing trusted registry.toml")?,
    )
}
pub fn package_path(id: &str) -> Result<String> {
    package_id(id)?;
    Ok(format!("packages/{}.toml", id.replace('.', "/")))
}
pub fn package(path: &str, text: &str) -> Result<registry::Record> {
    let id = path
        .strip_prefix("packages/")
        .and_then(|s| s.strip_suffix(".toml"))
        .context("invalid package path")?
        .replace('/', ".");
    ensure!(package_path(&id)? == path, "package path mismatch");
    registry::parse_publication(&id, text)
}
pub fn ownership(path: &str, text: &str) -> Result<Record> {
    let id = path
        .strip_prefix("namespaces/")
        .and_then(|s| s.strip_suffix(".toml"))
        .context("invalid ownership path")?;
    namespace(id)?;
    let r: Record =
        toml::from_str(text).map_err(|_| anyhow::anyhow!("invalid ownership record"))?;
    r.validate(id)?;
    Ok(r)
}
pub fn validate_base(files: &Files) -> Result<()> {
    config(files)?;
    for (name, text) in files {
        if name.starts_with("packages/") {
            let record = package(name, text)?;
            ensure!(
                files.contains_key(&format!("namespaces/{}.toml", record.package.namespace)),
                "package lacks trusted namespace ownership"
            );
        }
        if name.starts_with("namespaces/") {
            ownership(name, text)?;
        }
    }
    Ok(())
}
pub fn diff(base: &Files, dir: &Path) -> Result<Change> {
    let proposed = load(dir)?;
    ensure!(
        base.keys().all(|k| proposed.contains_key(k)),
        "registry file deletions are prohibited"
    );
    let mut changed = proposed.into_iter().filter(|(k, v)| base.get(k) != Some(v));
    let (path, text) = changed.next().context("no registry changes")?;
    ensure!(
        changed.next().is_none(),
        "submission must change exactly one record"
    );
    Ok(Change::Submission { path, text })
}
#[derive(Serialize)]
struct Search {
    schema: u32,
    packages: Vec<Entry>,
}
#[derive(Serialize)]
struct Entry {
    id: String,
    name: String,
    description: String,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    latest: Option<String>,
}
#[derive(Serialize)]
struct Names {
    schema: u32,
    namespaces: Vec<String>,
}

pub fn indexes(files: &mut Files) -> Result<()> {
    let mut names = Names {
        schema: 1,
        namespaces: vec![],
    };
    let mut search = Search {
        schema: 1,
        packages: vec![],
    };
    for (name, text) in files.iter() {
        if name.starts_with("namespaces/") {
            names.namespaces.push(ownership(name, text)?.namespace.id);
        }
        if name.starts_with("packages/") {
            let record = package(name, text)?;
            let p = record.package;
            let latest = record
                .versions
                .iter()
                .filter(|(_, r)| !r.yanked && p.status != "suspended")
                .filter_map(|(v, _)| Version::parse(v).ok())
                .filter(|v| v.pre.is_empty())
                .max()
                .map(|v| v.to_string());
            search.packages.push(Entry {
                id: p.id,
                name: p.name,
                description: p.description,
                kind: p.kind,
                status: p.status,
                latest,
            });
        }
    }
    let index = toml::to_string_pretty(&search)?;
    ensure!(
        names.namespaces.len() <= 512 && index.len() as u64 <= crate::cache::META,
        "generated index exceeds registry limits"
    );
    files.insert("namespaces.toml".into(), toml::to_string_pretty(&names)?);
    files.insert("search.toml".into(), index);
    Ok(())
}

pub fn export(files: &Files, dest: &Path) -> Result<()> {
    fs::create_dir(dest).context("export requires a new directory")?;
    for (name, text) in files {
        safe(name)?;
        let path = dest.join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::File::create_new(path)?.write_all(text.as_bytes())?;
    }
    Ok(())
}
