//! Offline S23 validation. All semantic checks consume the pinned snapshot.
use super::*;
use serde_json::Map;
type Obj = Map<String, Value>;
fn table(v: &Value) -> Result<&Obj> {
    v.as_object().context("expected JSON object")
}
pub(super) fn validate(
    root: &Path,
    pins: &Value,
    graph: &Graph,
    scorer: Option<&str>,
) -> Result<()> {
    let mut expected = BTreeMap::new();
    for name in ["network", "security", "access"] {
        if pins[name] != digest(&[]) {
            expected.insert(format!("{name}.json"), &pins[name]);
        }
    }
    if let Some(files) = pins["files"].as_object() {
        expected.extend(files.iter().map(|(n, v)| (n.clone(), v)));
    }
    if scorer.is_none() && expected.is_empty() && !root.exists() {
        return Ok(());
    }
    exact(root, expected.keys().map(String::as_str))
        .context("operator inventory must exactly match server.toml.operator")?;
    let mut docs = BTreeMap::new();
    let mut total = 0;
    for (path, pin) in expected {
        let file = root.join(&path);
        protected(&file).with_context(|| format!("protect operator/{path}"))?;
        let limit = if path == "network.json" {
            49152
        } else if path == "selection.json" || path.contains("/locales/") {
            65536
        } else {
            1 << 20
        };
        let raw = data(&file, limit).with_context(|| format!("operator/{path} exceeds limit"))?;
        total += raw.len();
        ensure!(
            total <= 16 << 20 && *pin == digest(&raw),
            "operator/{path} size or digest conflict. Restore the reviewed snapshot"
        );
        let doc = object(&raw).map_err(|_| {
            anyhow::anyhow!("operator/{path}: require a nonempty unique-key JSON object")
        })?;
        if matches!(
            path.as_str(),
            "security.json" | "network.json" | "access.json"
        ) {
            policy(path.trim_end_matches(".json"), &doc, &graph.caps)?;
        }
        docs.insert(path, doc);
    }
    if let Some(id) = scorer {
        let sec = docs
            .get("security.json")
            .context("priorityResource requires operator security")?;
        let owner = &sec["resources"][id];
        let scope = &owner["server"];
        let granted = |v: &Value| {
            v.as_array()
                .is_some_and(|a| a.iter().any(|c| c == "connections.admit"))
        };
        ensure!(
            graph
                .caps
                .get(id)
                .is_some_and(|caps| caps.iter().any(|c| c == "connections.admit"))
                && (granted(&owner["allow"]) || granted(&scope["allow"]))
                && ![sec, owner, scope].iter().any(|v| granted(&v["deny"])),
            "priorityResource requires effective connections.admit"
        );
    }
    let mut layers: BTreeMap<&str, BTreeMap<&str, &Value>> = BTreeMap::new();
    for (path, doc) in &docs {
        if path == "selection.json" {
            selection(doc, graph, docs.get("security.json")).context("operator/selection.json")?;
        }
        if let Some(rest) = path.strip_prefix("config/") {
            let (id, name) = rest.split_once('/').context("invalid configuration path")?;
            ensure!(
                graph.caps.contains_key(id),
                "operator/{path}: inactive resource"
            );
            if name.starts_with("locales/") {
                ensure!(
                    table(doc)?
                        .iter()
                        .all(|(k, v)| key(k) && v.as_str().is_some_and(|s| s.len() <= 4096)),
                    "invalid locale in {path}"
                );
            } else {
                layers.entry(id).or_default().insert(name, doc);
            }
        }
    }
    for (id, layers) in layers {
        snapshot(layers).with_context(|| format!("operator/config/{id}: invalid settings"))?;
    }
    Ok(())
}
fn selection(doc: &Value, graph: &Graph, security: Option<&Value>) -> Result<()> {
    let registry: Value = serde_json::from_str(include_str!("contract/providers.json"))?;
    ensure!(table(doc)?.len() == 2, "require slots and replacements");
    for group in ["slots", "replacements"] {
        for (name, choice) in table(&doc[group])? {
            let entry = registry[group]
                .get(name)
                .context("unknown or protected provider target")?;
            if group == "slots" && matches!(choice.as_str(), Some("off" | "native")) {
                continue;
            }
            let provider = choice["provider"].as_str().context("missing provider")?;
            ensure!(
                table(choice)?.len() == 2
                    && graph
                        .providers
                        .get(provider)
                        .is_some_and(|version| choice["version"] == *version),
                "provider must be a locked root or direct dependency at the exact version"
            );
            let sec = security.context("missing provider security policy")?;
            let owner = &sec["resources"][provider];
            let roles = entry["roles"].as_array().unwrap();
            ensure!(!roles.is_empty(), "provider has no server or client role");
            for role in roles {
                let scope = &owner[role.as_str().unwrap()];
                for grant in entry["grants"].as_array().unwrap() {
                    let has = |v: &Value| v.as_array().is_some_and(|a| a.contains(grant));
                    ensure!(
                        graph.caps[provider].iter().any(|c| grant == c)
                            && (has(&owner["allow"]) || has(&scope["allow"]))
                            && ![sec, owner, scope].iter().any(|v| has(&v["deny"])),
                        "missing provider grant {grant}"
                    );
                }
            }
        }
    }
    Ok(())
}
fn key(s: &str) -> bool {
    s.split('.').all(|part| {
        part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && part
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    })
}
fn kind(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_f64() => "number",
        Value::Number(_) => "integer",
        Value::String(_) => "string",
        Value::Object(_) => "object",
        Value::Array(_) => "array",
        Value::Null => "null",
    }
}
fn portable(v: &Value) -> Result<()> {
    fn size(v: &Value, depth: usize, n: &mut usize) -> Result<usize> {
        let mut total = 5;
        match v {
            Value::Array(a) => {
                *n += a.len();
                ensure!(
                    depth <= 16 && *n <= 1024 && a.windows(2).all(|p| kind(&p[0]) == kind(&p[1])),
                    "invalid configuration array"
                );
                for item in a {
                    total += size(item, depth + 1, n)?;
                }
            }
            Value::Object(o) => {
                *n += o.len();
                ensure!(depth <= 16 && *n <= 1024, "configuration object limit");
                for (k, item) in o {
                    total += 5 + k.len() + size(item, depth + 1, n)?;
                }
            }
            Value::String(s) => total += s.len(),
            Value::Bool(_) => total = 2,
            _ => {
                ensure!(
                    v.as_f64().is_some_and(|f| f.abs() <= 9007199254740991.),
                    "invalid number or null"
                );
                total = 9;
            }
        }
        Ok(total)
    }
    ensure!(size(v, 1, &mut 0)? <= 65536, "configuration exceeds 64 KiB");
    Ok(())
}
pub(in crate::server) fn value(r: &Value, v: &Value) -> Result<()> {
    portable(v)?;
    ensure!(
        r["kind"] == kind(v) || (r["kind"] == "number" && kind(v) == "integer"),
        "wrong value type"
    );
    if let Some(a) = r["enum"].as_array() {
        ensure!(a.contains(v), "unknown enum member");
    }
    if let Some(a) = v.as_array() {
        ensure!(
            a.iter().all(|x| r["items"] == kind(x)),
            "wrong element type"
        );
    }
    if let Some(x) = v.as_f64() {
        ensure!(
            x >= r["min"].as_f64().unwrap_or(x) && x <= r["max"].as_f64().unwrap_or(x),
            "value out of range"
        );
    }
    Ok(())
}
fn visit(prefix: &str, node: &Value, rules: &Obj, server: bool, out: &mut Obj) -> Result<()> {
    for (part, v) in table(node)? {
        ensure!(key(part) && !part.contains('.'), "invalid key");
        let name = format!("{prefix}{part}");
        if let Some(rule) = rules.get(&name) {
            ensure!(
                server == (rule["visibility"] == "server"),
                "wrong layer for {name}"
            );
            value(rule, v).with_context(|| name.clone())?;
            out.insert(name, v.clone());
        } else {
            let prefix = format!("{name}.");
            ensure!(
                rules.keys().any(|k| k.starts_with(&prefix)),
                "unknown setting {name}"
            );
            visit(&prefix, v, rules, server, out)?;
        }
    }
    Ok(())
}
pub(in crate::server) fn snapshot(mut layers: BTreeMap<&str, &Value>) -> Result<()> {
    let schema = layers.remove("rules.json").context("missing rules.json")?;
    ensure!(
        table(schema)?.len() == 2 && schema["version"].as_u64().is_some_and(|n| n > 0),
        "invalid rule version"
    );
    let rules = table(&schema["rules"])?;
    let mut out = Obj::new();
    for (name, r) in rules {
        ensure!(
            name.len() <= 96
                && key(name)
                && !rules.keys().any(|k| k.starts_with(&format!("{name}."))),
            "invalid rule name"
        );
        ensure!(
            table(r)?.keys().all(|k| matches!(
                k.as_str(),
                "kind" | "visibility" | "required" | "min" | "max" | "enum" | "items" | "fallback"
            )),
            "unknown rule property"
        );
        let kind = r["kind"].as_str().context("missing rule kind")?;
        let scalar = |k: &str| matches!(k, "integer" | "number" | "object" | "string" | "boolean");
        ensure!(
            (scalar(kind) || kind == "array")
                && matches!(r["visibility"].as_str(), Some("public" | "server"))
                && r.get("required").is_none_or(Value::is_boolean),
            "invalid rule"
        );
        ensure!(
            if kind == "array" {
                r["items"].as_str().is_some_and(scalar)
            } else {
                r.get("items").is_none()
            },
            "invalid items"
        );
        for k in ["min", "max"] {
            if let Some(n) = r.get(k) {
                ensure!(
                    matches!(kind, "integer" | "number") && n.is_number(),
                    "invalid range"
                );
                portable(n)?;
            }
        }
        if let (Some(a), Some(b)) = (r["min"].as_f64(), r["max"].as_f64()) {
            ensure!(a <= b, "reversed range");
        }
        if let Some(e) = r.get("enum") {
            let a = e.as_array().context("expected enum array")?;
            ensure!(
                kind == "string"
                    && !a.is_empty()
                    && a.iter().all(Value::is_string)
                    && a.iter().collect::<std::collections::HashSet<_>>().len() == a.len(),
                "invalid enum"
            );
        }
        if let Some(v) = r.get("fallback") {
            ensure!(r["visibility"] == "public", "server fallback forbidden");
            value(r, v)?;
            out.insert(name.clone(), v.clone());
        }
    }
    for name in [
        "defaults.json",
        "overrides.json",
        "environment.json",
        "server.json",
    ] {
        if let Some(layer) = layers.get(name) {
            ensure!(
                table(layer)?.len() == 2 && layer["version"] == schema["version"],
                "wrong layer version"
            );
            visit("", &layer["values"], rules, name == "server.json", &mut out)?;
        }
    }
    ensure!(
        rules
            .iter()
            .all(|(k, r)| r["required"] != true || out.contains_key(k)),
        "required setting missing"
    );
    portable(&Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_invalid_layers_and_unapproved_providers() -> Result<()> {
        let schema = json!({"version":1,"rules":{"echo.limit":{"kind":"integer","visibility":"server","min":1,"max":10,"required":true}}});
        let good = json!({"version":1,"values":{"echo":{"limit":2}}});
        snapshot(BTreeMap::from([
            ("rules.json", &schema),
            ("server.json", &good),
        ]))?;
        for (k, bad) in [
            ("defaults.json", good.clone()),
            (
                "server.json",
                json!({"version":1,"values":{"echo":{"limit":11}}}),
            ),
            ("server.json", json!({"version":2,"values":{}})),
        ] {
            assert!(snapshot(BTreeMap::from([("rules.json", &schema), (k, &bad)])).is_err());
        }
        let g = Graph::default();
        assert!(selection(&json!({"slots":{"hud":{"provider":"demo.echo","version":"1.0.0"}},"replacements":{}}),&g,None).is_err());
        assert!(
            selection(
                &json!({"slots":{},"replacements":{"unknown":"off"}}),
                &g,
                None
            )
            .is_err()
        );
        Ok(())
    }
}
