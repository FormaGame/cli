use super::{
    check::Tools,
    sdk,
    session::{self, Peer, STOP},
};
use crate::local::development;
use anyhow::{Result, ensure};
use std::{collections::BTreeSet, path::Path, sync::atomic::Ordering};
use std::{
    path::PathBuf,
    thread::sleep,
    time::{Duration, SystemTime},
};
use walkdir::WalkDir;

fn snapshot(dirs: &[PathBuf]) -> Result<Vec<(PathBuf, u64, SystemTime)>> {
    let mut files = vec![];
    for dir in dirs {
        for entry in WalkDir::new(dir)
            .follow_root_links(false)
            .into_iter()
            .filter_entry(|entry| {
                let n = entry.file_name().to_string_lossy();
                entry.depth() == 0
                    || (!crate::manifest::excluded(&n)
                        && !matches!(n.as_ref(), "build" | "resources" | "__pycache__")
                        && !n.ends_with('~')
                        && !n.ends_with(".tmp")
                        && !n.ends_with(".swp"))
            })
        {
            let entry = entry?;
            if entry.file_type().is_dir() {
                continue;
            }
            let meta = entry.metadata()?;
            files.push((entry.into_path(), meta.len(), meta.modified()?));
        }
    }
    files.sort_unstable();
    Ok(files)
}
fn guard() -> Result<std::fs::File> {
    sdk::store::directory(Path::new(".forma"))?;
    let path = Path::new(".forma/dev.guard");
    sdk::store::safe(path)?;
    let file = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .map_err(|_| anyhow::anyhow!("forma dev already running for this experience"))?;
    Ok(file)
}
// Native reload owns the reverse dependency closure. Never send a second
// request for a dependent already covered by the same root.
fn reload_root<'a>(
    changed: &'a [String],
    lock: &crate::resolver::Lock,
) -> Result<(&'a str, Vec<String>)> {
    for root in changed {
        let mut affected = BTreeSet::from([root.as_str()]);
        loop {
            let before = affected.len();
            for p in &lock.package {
                if p.dependencies
                    .iter()
                    .any(|id| affected.contains(id.as_str()))
                {
                    affected.insert(&p.id);
                }
            }
            if before == affected.len() {
                break;
            }
        }
        if changed.iter().all(|id| affected.contains(id.as_str())) {
            let dependants = lock
                .package
                .iter()
                .filter(|p| {
                    p.kind == "resource" && p.id != *root && affected.contains(p.id.as_str())
                })
                .map(|p| p.id.clone())
                .collect();
            return Ok((root, dependants));
        }
    }
    anyhow::bail!(
        "independent changes require separate saves or a fresh launch. No atomic batch reload in IPC 2"
    )
}
fn start(path: Option<PathBuf>) -> Result<Option<Peer>> {
    let client = super::client::resolve(path)?;
    #[cfg(windows)]
    {
        let (lock, resources) = development::snapshot()?;
        let mut peer = session::launch(&client.exe, client.ipc, client.extra)?;
        peer.start(&lock, resources)?;
        Ok(Some(peer))
    }
    #[cfg(not(windows))]
    {
        eprintln!("Native duplex launch unavailable on this platform. Manual reload only.");
        super::launch(Some(client.exe), false, false)?;
        Ok(None)
    }
}
pub fn run(once: bool, client: Option<PathBuf>, offline: bool, watch_only: bool) -> Result<()> {
    development::validate_manifest()?;
    let _guard = guard()?;
    ctrlc::set_handler(|| STOP.store(true, Ordering::Relaxed))?;
    let sdk = if watch_only || (once && client.is_none()) {
        sdk::current()?
    } else {
        Some(sdk::required(offline)?)
    };
    let tools = Tools::discover();
    if !Path::new("forma.lock").try_exists()? || !Path::new("resources").try_exists()? {
        crate::local::apply(
            None,
            crate::local::Options {
                offline: true,
                locked: Path::new("forma.lock").try_exists()?,
                ..Default::default()
            },
        )?;
    }
    let sources = development::sources()?;
    let dirs: Vec<_> = sources.values().cloned().collect();
    ensure!(
        !dirs.is_empty(),
        "bind a local directory with forma add first"
    );
    let validate = |p: &crate::archive::Project| -> Result<()> {
        if let Some(sdk) = &sdk {
            sdk.check_runtime(p)?;
        }
        for msg in tools.validate(p)? {
            eprintln!("{msg}");
        }
        Ok(())
    };
    for p in &dirs {
        validate(&crate::archive::Project::load(p)?)?;
    }
    if let Some(sdk) = &sdk {
        sdk::link(Path::new("."), sdk)?;
    }
    let mut seen = snapshot(&dirs)?;
    development::refresh(&sources, validate, |_, _| Ok(()))?;
    development::inspect(validate)?;
    if once && client.is_none() {
        return Ok(());
    }
    let mut peer = if watch_only { None } else { start(client)? };
    if once {
        if let Some(p) = peer.as_mut() {
            p.stop()?;
        }
        return Ok(());
    }
    let mut expected = development::lock_digest()?;
    println!("Watching {} editable sources", dirs.len());
    while !STOP.load(Ordering::Relaxed) {
        sleep(Duration::from_millis(75));
        if let Some(p) = peer.as_mut() {
            p.idle()?;
        }
        ensure!(
            expected == development::lock_digest()?,
            "forma.lock changed outside this session. Review it and restart forma dev"
        );
        let Ok(next) = snapshot(&dirs) else { continue };
        if next == seen {
            continue;
        }
        sleep(Duration::from_millis(150));
        if snapshot(&dirs).ok().as_ref() != Some(&next) {
            continue;
        }
        seen = next;
        let mut dependants = Vec::new();
        let mut uncertain = false;
        let result = development::refresh(&sources, validate, |changed, lock| {
            let digest = development::lock_digest()?;
            if let Some(p) = peer.as_mut() {
                let (id, affected) = reload_root(changed, lock)?;
                dependants = affected;
                let pins = lock
                    .package
                    .iter()
                    .filter(|p| p.kind == "resource" && changed.contains(&p.id))
                    .map(|p| (p.id.clone(), p.checksum.clone()))
                    .collect::<std::collections::BTreeMap<_, _>>();
                ensure!(
                    pins.len() == changed.len(),
                    "bundle changes require a fresh launch"
                );
                uncertain = true;
                p.reload(id, pins, &digest)?;
                uncertain = false;
            } else {
                for id in changed {
                    println!("Refreshed disk. In Forma use /dev resources reload {id}");
                }
            }
            expected = digest;
            Ok(())
        });
        if let Err(e) = result {
            if uncertain && !e.is::<session::Rejected>() {
                return Err(e);
            }
            eprintln!("Refresh rejected. {e}");
        } else if let Some(p) = peer.as_mut() {
            for id in dependants {
                p.inspect(&id)?;
            }
        }
    }
    if let Some(p) = peer.as_mut() {
        p.stop()?;
    }
    Ok(())
}
