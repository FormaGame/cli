//! Closed JSON Schema vocabulary emitted by 09D server_schema.py and policy.py.
//! Schemas are compiled into the CLI, never loaded from a server or package.
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{collections::HashSet, sync::LazyLock};

macro_rules! schema {
    ($name:ident,$file:literal) => {
        pub static $name: LazyLock<Value> = LazyLock::new(|| {
            serde_json::from_str(include_str!(concat!("contract/", $file, ".schema.json"))).unwrap()
        });
    };
}
schema!(SERVER, "server");
schema!(ARTIFACT, "artifact");
schema!(NETWORK, "network");
schema!(ACCESS, "access");
schema!(SECURITY, "security");
schema!(DISCOVERY, "discovery");
schema!(CONTROL, "control");

fn pattern(regex: &str, v: &str) -> Result<bool> {
    static CACHE: LazyLock<std::sync::Mutex<std::collections::HashMap<String, regex::Regex>>> =
        LazyLock::new(Default::default);
    let mut map = CACHE.lock().unwrap();
    if !map.contains_key(regex) {
        // Rust regex has no lookahead. Check these two reserved keys explicitly.
        let rule = regex.replace("(?!(?:sender|requestId)$)", "");
        map.insert(regex.into(), regex::Regex::new(&rule)?);
    }
    Ok(!(regex.contains("(?!") && matches!(v, "sender" | "requestId")) && map[regex].is_match(v))
}
pub fn check(rule: &Value, v: &Value, path: &str) -> Result<()> {
    if let Some(forms) = rule["oneOf"].as_array() {
        ensure!(
            forms.iter().filter(|f| check(f, v, path).is_ok()).count() == 1,
            "{path}: expected exactly one permitted schema"
        );
        return Ok(());
    }
    if let Some(c) = rule.get("const") {
        ensure!(c == v, "{path}: expected {c}");
        return Ok(());
    }
    let bounds = |n: u64, min: &str, max: &str| -> Result<()> {
        let lo = rule[min].as_u64().unwrap_or(0);
        let hi = rule[max].as_u64().unwrap_or(9007199254740991);
        ensure!((lo..=hi).contains(&n), "{path}: expected {lo}..{hi}");
        Ok(())
    };
    match rule["type"].as_str() {
        Some("object") => {
            let obj = v
                .as_object()
                .with_context(|| format!("{path}: expected table"))?;
            bounds(obj.len() as u64, "minProperties", "maxProperties")?;
            if let Some(keys) = rule["required"].as_array() {
                for key in keys {
                    let k = key.as_str().unwrap();
                    ensure!(obj.contains_key(k), "{path}.{k}: required field missing")
                }
            }
            for (k, val) in obj {
                if let Some(names) = rule.get("propertyNames") {
                    check(names, &Value::String(k.clone()), path)?;
                    if path.ends_with(".resources") || path.ends_with(".routes") {
                        crate::package_id(k)?;
                    }
                }
                let field = rule["properties"]
                    .get(k)
                    .unwrap_or(&rule["additionalProperties"]);
                ensure!(
                    field.is_object(),
                    "{path}: remove unknown field {}",
                    k.escape_default()
                );
                check(field, val, &format!("{path}.{}", k.escape_default()))?;
            }
        }
        Some("array") => {
            let items = v
                .as_array()
                .with_context(|| format!("{path}: expected list"))?;
            bounds(items.len() as u64, "minItems", "maxItems")?;
            if rule["uniqueItems"] == true {
                ensure!(
                    items.iter().collect::<HashSet<_>>().len() == items.len(),
                    "{path}: remove duplicates"
                )
            }
            for (i, item) in items.iter().enumerate() {
                check(&rule["items"], item, &format!("{path}[{i}]"))?;
            }
        }
        Some("integer") => bounds(
            v.as_u64()
                .with_context(|| format!("{path}: expected unsigned integer"))?,
            "minimum",
            "maximum",
        )?,
        Some("number") => {
            let x = v.as_f64().context("expected number")?;
            ensure!(
                x.is_finite()
                    && x >= rule["minimum"].as_f64().unwrap_or(f64::MIN)
                    && x <= rule["maximum"].as_f64().unwrap_or(f64::MAX),
                "number out of bounds"
            );
        }
        Some("boolean") => ensure!(v.is_boolean(), "{path}: expected boolean"),
        Some("string") | None if rule.get("pattern").is_some() || rule["type"] == "string" => {
            let value = v
                .as_str()
                .with_context(|| format!("{path}: expected text"))?;
            bounds(value.chars().count() as u64, "minLength", "maxLength")?;
            if let Some(options) = rule["enum"].as_array() {
                ensure!(
                    options.contains(v),
                    "{path}: choose one of {}",
                    rule["enum"]
                );
            }
            if let Some(p) = rule["pattern"].as_str() {
                ensure!(pattern(p, value)?, "{path}: invalid format");
            }
        }
        _ => bail!("{path}: unsupported schema rule"),
    }
    Ok(())
}
pub fn slug(name: &str) -> Result<()> {
    check(
        &SERVER["properties"]["profile"],
        &Value::String(name.to_owned()),
        "profile",
    )?;
    ensure!(!crate::reserved_file(name), "profile: reserved device name");
    Ok(())
}
schema!(INVENTORY, "inventory");
schema!(LOCALDEVELOPMENT, "localDevelopment");
schema!(MODERATION, "moderation");
schema!(PLAN, "plan");
schema!(PROGRESS, "progress");
schema!(PROVIDERS, "providers");
schema!(PUBLISHER, "publisher");
schema!(RECIPE, "recipe");
schema!(RESULT, "result");
schema!(SETTINGS, "settings");
