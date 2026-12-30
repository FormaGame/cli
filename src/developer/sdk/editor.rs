use super::{
    Sdk,
    manifest::object,
    store::{atomic, directory, safe},
};
use crate::{cache::digest, signing::read};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::path::Path;

const LIB: &str = ".forma/forma.lua";
fn settings(root: &Path) -> Result<Option<Vec<u8>>> {
    let path = root.join(".luarc.json");
    let mut cfg = if safe(&path)? {
        object(&read(&path, 256 * 1024)?)?
    } else {
        json!({})
    };
    let before = cfg.clone();
    if cfg.get("runtime").is_some() && cfg.get("runtime.version").is_none() {
        ensure!(cfg["runtime"].is_object(), "invalid LuaLS runtime settings");
        cfg["runtime"]["version"] = json!("Lua 5.4");
    } else {
        cfg["runtime.version"] = json!("Lua 5.4");
    }
    let nested = cfg.get("workspace").is_some() && cfg.get("workspace.library").is_none();
    let (obj, key) = if nested {
        (&mut cfg["workspace"], "library")
    } else {
        (&mut cfg, "workspace.library")
    };
    let libs = obj
        .as_object_mut()
        .context("invalid LuaLS workspace")?
        .entry(key)
        .or_insert(json!([]))
        .as_array_mut()
        .context("expected workspace.library array")?;
    let mut found = false;
    libs.retain(|v| {
        if v.as_str()
            .is_some_and(|s| s.replace('\\', "/").trim_start_matches("./") == LIB)
        {
            return !std::mem::replace(&mut found, true);
        }
        true
    });
    if !found {
        libs.push(json!(LIB));
    }
    if before == cfg {
        return Ok(None);
    }
    let mut out = serde_json::to_vec_pretty(&cfg)?;
    out.push(b'\n');
    ensure!(out.len() <= 256 * 1024, "LuaLS configuration too large");
    Ok(Some(out))
}
pub fn linked(root: &Path, sdk: &Sdk) -> bool {
    read(&root.join(".forma/forma.d.ts"), 4 << 20).is_ok_and(|b| b == sdk.webui)
        && safe(&root.join(".forma")).unwrap_or(false)
        && safe(&root.join(LIB)).unwrap_or(false)
        && read(&root.join(LIB), 4 << 20).is_ok_and(|b| b == sdk.annotations)
        && matches!(settings(root), Ok(None))
}
pub fn link(root: &Path, sdk: &Sdk) -> Result<()> {
    ensure!(sdk.compatible(), "select a supported Lua SDK");
    let dir = root.join(".forma");
    directory(&dir)?;
    let dest = root.join(LIB);
    let marker = dir.join("forma.lua.sha256");
    let managed = safe(&marker)?.then(|| read(&marker, 64)).transpose()?;
    let hash = digest(&sdk.annotations);
    if safe(&dest)? {
        let existing = read(&dest, 4 << 20)?;
        ensure!(
            existing == sdk.annotations || managed.as_deref() == Some(digest(&existing).as_bytes()),
            "unrecognized or edited .forma/forma.lua. Back it up and move it before running forma sdk repair"
        );
    }
    let web = dir.join("forma.d.ts");
    if !safe(&web)? {
        atomic(&web, &sdk.webui)?;
    } else {
        ensure!(
            read(&web, 4 << 20)? == sdk.webui,
            "back up edited .forma/forma.d.ts before linking"
        );
    }
    let config = settings(root);
    if let Ok(Some(bytes)) = &config {
        atomic(&root.join(".luarc.json"), bytes)?;
    }
    if read(&dest, 4 << 20).ok().as_ref() != Some(&sdk.annotations) {
        atomic(&dest, &sdk.annotations)?;
    }
    if managed.as_deref() != Some(hash.as_bytes()) {
        atomic(&marker, hash.as_bytes())?;
    }
    if config.is_err() {
        eprintln!(
            "Preserved unsupported .luarc.json. Fix the JSON and run forma sdk repair to enable autocomplete."
        );
    }
    Ok(())
}
