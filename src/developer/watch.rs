use super::{check::Tools, launch};
use crate::local::development;
use anyhow::{Result, ensure};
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
pub fn run(once: bool, client: Option<PathBuf>) -> Result<()> {
    let sources = development::sources()?;
    let dirs: Vec<_> = sources.values().cloned().collect();
    ensure!(
        !dirs.is_empty(),
        "bind local directories with forma add ../resource first"
    );
    let tools = Tools::discover();
    if !tools.has_compiler() {
        eprintln!("Lua syntax unavailable. Set FORMA_LUAC before refreshing scripts");
    }
    let refresh = || -> Result<()> {
        let ids = development::refresh(&sources, |p| {
            ensure!(
                tools.has_compiler() || !p.names().any(|n| n.ends_with(".lua")),
                "Lua 5.4 compiler required to refresh scripts safely"
            );
            for msg in tools.validate(p)? {
                eprintln!("{msg}")
            }
            Ok(())
        })?;
        for id in ids {
            println!(
                "Refreshed {id} on disk. In a compatible client use /dev resources reload {id}"
            );
        }
        Ok(())
    };
    let mut seen = snapshot(&dirs)?;
    refresh()?;
    development::inspect(|p| {
        for msg in tools.validate(p)? {
            eprintln!("{msg}");
        }
        Ok(())
    })?;
    if client.is_some() {
        launch(client, false, false)?;
    }
    if once {
        return Ok(());
    }
    println!("Watching {} local sources", dirs.len());
    loop {
        sleep(Duration::from_millis(300));
        let next = match snapshot(&dirs) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Watch: {e}");
                continue;
            }
        };
        if next == seen {
            continue;
        }
        sleep(Duration::from_millis(250));
        if snapshot(&dirs).ok().as_ref() != Some(&next) {
            continue;
        }
        seen = next;
        if let Err(e) = refresh() {
            eprintln!("Refresh failed: {e:#}");
        }
    }
}
