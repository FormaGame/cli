//! Closed subset used by the three pinned SDK schemas. No project schemas or external refs.
use super::super::sdk::manifest::object;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
#[cfg(any(windows, test))]
use std::io::{Read, Write};
use std::{
    collections::HashSet,
    sync::{LazyLock, Mutex},
};
#[cfg(any(windows, test))]
pub const LIMIT: usize = 65536;
static V1: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("message.schema.json")).unwrap());
static V2: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("consent.schema.json")).unwrap());
static EXTRA: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("diagnostics.schema.json")).unwrap());
fn pattern(p: &str, s: &str) -> bool {
    static CACHE: LazyLock<Mutex<std::collections::HashMap<String, regex::Regex>>> =
        LazyLock::new(Default::default);
    let mut cache = CACHE.lock().unwrap();
    cache
        .entry(p.into())
        .or_insert_with(|| regex::Regex::new(p).unwrap())
        .is_match(s)
        && (!p.starts_with("^[a-z0-9]") || crate::package_id(s).is_ok())
}
fn fits(doc: &Value, s: &Value, x: &Value) -> bool {
    if let Some(reference) = s["$ref"].as_str() {
        return fits(doc, doc.pointer(&reference[1..]).unwrap(), x);
    }
    if let Some(c) = s.get("const") {
        return c == x;
    }
    if s["enum"].as_array().is_some_and(|valid| !valid.contains(x)) {
        return false;
    }
    let range = |n: u64, lo: &str, hi: &str| {
        n >= s[lo].as_u64().unwrap_or(0) && n <= s[hi].as_u64().unwrap_or(9007199254740991)
    };
    match s["type"].as_str() {
        Some("object") => x.as_object().is_some_and(|map| {
            let props = s["properties"].as_object().unwrap();
            map.len() == props.len()
                && map
                    .iter()
                    .all(|(k, v)| props.get(k).is_some_and(|rule| fits(doc, rule, v)))
        }),
        Some("array") => x.as_array().is_some_and(|a| {
            range(a.len() as u64, "minItems", "maxItems")
                && a.iter().all(|e| fits(doc, &s["items"], e))
                && (s["uniqueItems"] != true || a.iter().collect::<HashSet<_>>().len() == a.len())
        }),
        Some("string") => x.as_str().is_some_and(|v| {
            !v.contains('\0')
                && range(v.chars().count() as u64, "minLength", "maxLength")
                && s["pattern"].as_str().is_none_or(|p| pattern(p, v))
        }),
        Some("integer") => x.as_u64().is_some_and(|v| range(v, "minimum", "maximum")),
        Some("boolean") => x.is_boolean(),
        _ => false,
    }
}
fn valid(doc: &Value, x: &Value) -> bool {
    doc["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["properties"]["method"]["const"] == x["method"] && fits(doc, s, x))
}
pub fn validate(x: &Value, version: u8, extra: bool, size: usize) -> Result<()> {
    ensure!(
        x["v"] == version
            && match version {
                1 => valid(&V1, x),
                2 => valid(&V2, x) || (extra && size <= 8192 && valid(&EXTRA, x)),
                _ => false,
            },
        "unexpected developer protocol frame or fields"
    );
    Ok(())
}
#[cfg(any(windows, test))]
pub fn read(mut r: impl Read) -> Result<Vec<u8>> {
    let mut prefix = [0; 4];
    r.read_exact(&mut prefix[..1])
        .context("developer session disconnected")?;
    r.read_exact(&mut prefix[1..])
        .context("truncated developer frame header")?;
    let n = u32::from_le_bytes(prefix) as usize;
    ensure!((1..=LIMIT).contains(&n), "invalid developer frame length");
    let mut bytes = vec![0; n];
    r.read_exact(&mut bytes)
        .context("truncated developer frame")?;
    Ok(bytes)
}
pub fn decode(bytes: &[u8]) -> Result<Value> {
    let mut quoted = false;
    let mut escape = false;
    let mut depth = 0u8;
    for &c in bytes {
        if escape {
            escape = false;
            continue;
        }
        match c {
            b'\\' if quoted => escape = true,
            b'"' => quoted = !quoted,
            b'[' | b'{' if !quoted => {
                depth += 1;
                ensure!(depth <= 8, "excessive developer frame depth");
            }
            b']' | b'}' if !quoted => {
                depth = depth.checked_sub(1).context("invalid frame nesting")?
            }
            _ => {}
        }
    }
    object(bytes).map_err(|_| anyhow::anyhow!("invalid developer frame JSON"))
}
#[cfg(any(windows, test))]
pub fn write(mut w: impl Write, x: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(x)?;
    ensure!(bytes.len() <= LIMIT, "developer request too large");
    w.write_all(&(bytes.len() as u32).to_le_bytes())?;
    w.write_all(&bytes)?;
    w.flush()?;
    Ok(())
}
