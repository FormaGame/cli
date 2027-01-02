//! 09D offline consumer. Trusted inputs come from the operator or installer.
//! Validation never contacts an origin, invokes a shell or grants execution.
use super::*;
use crate::{
    archive::Project,
    cache::digest,
    resolver::{Lock, Pin},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::{BTreeMap, BTreeSet};

pub fn document(raw: &[u8]) -> Result<Value> {
    ensure!(raw.len() <= 4 << 20, "deployment document too large");
    object(raw)
}

// SDK package.encode uses ASCII escapes (including surrogate pairs) and LF.
fn encoded(doc: &Value) -> Result<Vec<u8>> {
    use std::fmt::Write;
    // Python uses scientific notation outside [1e-4, 1e16), with
    // signed exponents padded to two digits. Preserve 1 versus 1.0.
    fn emit(v: &Value, depth: usize, out: &mut String) -> Result<()> {
        ensure!(depth <= 128, "document nesting too deep");
        if v.is_f64() {
            let x = v.as_f64().unwrap();
            if x != 0.0 && !(1e-4..1e16).contains(&x.abs()) {
                let raw = format!("{x:e}");
                let (mantissa, e) = raw.split_once('e').unwrap();
                write!(out, "{mantissa}e{:+03}", e.parse::<i32>()?)?;
            } else {
                write!(out, "{x:?}")?;
            }
        } else if v.is_object() || v.is_array() {
            let object = v.is_object();
            out.push(if object { '{' } else { '[' });
            let mut first = true;
            let mut item = |key: Option<&str>, value: &Value| -> Result<()> {
                if !first {
                    out.push(',')
                }
                first = false;
                write!(out, "\n{:width$}", "", width = 2 * (depth + 1))?;
                if let Some(k) = key {
                    write!(out, "{}: ", serde_json::to_string(k)?)?;
                }
                emit(value, depth + 1, out)
            };
            if let Some(map) = v.as_object() {
                for (k, x) in map.iter().collect::<BTreeMap<_, _>>() {
                    item(Some(k), x)?;
                }
            } else {
                for x in v.as_array().unwrap() {
                    item(None, x)?;
                }
            }
            if !first {
                write!(out, "\n{:width$}", "", width = 2 * depth)?;
            }
            out.push(if object { '}' } else { ']' });
        } else {
            out.push_str(&serde_json::to_string(v)?)
        }
        Ok(())
    }
    let mut raw = String::new();
    emit(doc, 0, &mut raw)?;
    let mut s = String::new();
    for c in raw.chars() {
        if c < '\u{7f}' {
            s.push(c)
        } else {
            for u in c.encode_utf16(&mut [0; 2]) {
                write!(s, "\\u{u:04x}")?;
            }
        }
    }
    s.push('\n');
    Ok(s.into_bytes())
}
fn hash(doc: &Value) -> Result<String> {
    Ok(digest(&encoded(doc)?))
}
fn signed(raw: &[u8], proof: &[u8], key: &[u8], rule: &Value) -> Result<Value> {
    ensure!(
        proof.len() <= 1024 && raw.len() <= 4 << 20,
        "oversize proof"
    );
    let sig = object(proof)?;
    let id = digest(key);
    ensure!(
        key.len() == 32
            && id != sdk::manifest::FIXTURE
            && STANDARD.encode(key) != sdk::manifest::PUBLIC,
        "independent signing key required"
    );
    ensure!(
        sig.as_object().unwrap().len() == 4
            && sig["schema"] == 1
            && sig["algorithm"] == "Ed25519"
            && sig["key_id"] == id,
        "invalid signature envelope"
    );
    let bytes = STANDARD.decode(sig["signature"].as_str().context("missing proof")?)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(raw, &bytes)
        .map_err(|_| anyhow::anyhow!("signature mismatch"))?;
    let doc = document(raw)?;
    schema::check(rule, &doc, "signed document")?;
    ensure!(doc["fingerprint"] == FINGERPRINT, "incompatible Framework");
    Ok(doc)
}
/// Verify one exact projected archive before staging. Owners are keyed by
/// full package ID. Engineering proofs cannot assert production identity.
pub fn verify_package(
    raw: &[u8],
    proof: &[u8],
    blob: &[u8],
    key: &[u8],
    owners: &Value,
    channel: &str,
    role: &str,
) -> Result<Project> {
    let doc = signed(raw, proof, key, &schema::PUBLISHER)?;
    let id = doc["package"].as_str().unwrap();
    let signer = digest(key);
    ensure!(
        doc["publisher"] == signer
            && doc["role"] == role
            && doc["channel"] == channel
            && doc["sha256"] == digest(blob)
            && owners[id] == json!({"channel":channel,"publisher":signer}),
        "package proof or exact owner mismatch"
    );
    let p = Project::inspect_bytes(blob)?;
    let m = p.manifest();
    ensure!(
        m.package.id == id
            && doc["version"] == m.package.version
            && m.artifact_role.as_deref().unwrap_or("full") == role,
        "package role or identity mismatch"
    );
    Ok(p)
}
/// An approved source, independent of any URL or owner named by the recipe.
pub struct Authority<'a> {
    pub id: &'a str,
    pub version: &'a str,
    pub sha256: &'a str,
    pub publisher: &'a str,
    pub source: &'a str,
    pub origin: &'a str,
    pub key: &'a [u8],
}
pub struct Recipe(Value);
impl Recipe {
    pub fn local(raw: &[u8]) -> Result<Self> {
        let doc = document(raw)?;
        schema::check(&schema::RECIPE, &doc, "recipe")?;
        ensure!(
            matches!(doc["source"].as_str(), Some("local" | "import"))
                && doc.get("origin").is_none()
                && (doc["source"] == "import") == doc.get("importSha256").is_some(),
            "invalid local source"
        );
        Self::checked(doc)
    }
    pub fn remote(raw: &[u8], proof: &[u8], a: Authority<'_>) -> Result<Self> {
        let doc = signed(raw, proof, a.key, &schema::RECIPE)?;
        ensure!(
            matches!(a.source, "official" | "community")
                && digest(raw) == a.sha256
                && doc["version"] == a.version
                && doc["source"] == a.source
                && doc["origin"] == a.origin
                && doc["publisher"] == a.publisher
                && doc["id"] == a.id
                && doc.get("importSha256").is_none()
                && a.origin.strip_prefix("https://").is_some_and(valid_host),
            "unapproved recipe origin or owner"
        );
        Self::checked(doc)
    }
    fn checked(doc: Value) -> Result<Self> {
        ensure!(
            doc["fingerprint"] == FINGERPRINT,
            "wrong recipe fingerprint"
        );
        Ok(Self(doc))
    }
    /// Materialize inside a fresh, private staging area. The supplied objects
    /// must have already passed operator approval and (for remote sources)
    /// publisher verification. Nothing is activated or executed.
    pub fn stage(
        &self,
        parent: &Path,
        selected: &[String],
        definitions: &Value,
        objects: &BTreeMap<String, Project>,
    ) -> Result<Option<tempfile::TempDir>> {
        let bytes = self.lock(selected, definitions)?;
        if bytes.is_empty() {
            return Ok(None);
        }
        let lock: Lock = toml::from_str(std::str::from_utf8(&bytes)?)?;
        let mut catalog = crate::resolver::Catalog::new();
        let mut sources = BTreeMap::new();
        for pin in &lock.package {
            let project = objects.get(&pin.id).context("missing approved package")?;
            let candidate = crate::local::from_project(project, &pin.origin, "path")?;
            ensure!(&candidate.pin == pin, "package differs from approved pin");
            let row = self.0["packages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == pin.id)
                .context("missing recipe entry")?;
            let expected: BTreeSet<String> = serde_json::from_value(row["capabilities"].clone())?;
            ensure!(
                project
                    .manifest()
                    .package
                    .capabilities
                    .iter()
                    .cloned()
                    .collect::<BTreeSet<_>>()
                    == expected,
                "package grant mismatch"
            );
            catalog.insert(pin.id.clone(), vec![candidate]);
            sources.insert(&pin.id, &pin.origin);
        }
        let solved =
            crate::resolver::resolve(lock.roots.clone(), &mut catalog, &lock.package, |_| {
                bail!("missing package in staged closure")
            })?;
        ensure!(solved == lock, "frozen resolution differs");
        let stage = tempfile::tempdir_in(parent)?;
        let root = stage.path();
        fs::create_dir(root.join("packages"))?;
        fs::create_dir(root.join("resources"))?;
        fs::write(
            root.join("experience.toml"),
            toml::to_string(&json!({"schema":1,"dependencies":lock.roots,"sources":sources}))?,
        )?;
        fs::write(root.join("forma.lock"), bytes)?;
        for pin in &lock.package {
            let p = &objects[&pin.id];
            p.stage(&root.join(&pin.origin))?;
            if pin.kind == "resource" {
                p.stage(&root.join("resources").join(&pin.id))?;
            }
        }
        Ok(Some(stage))
    }
    /// Exact solver. Validate even unselected candidates before projecting
    /// the dependency closure. Return zero bytes for the empty Greybox.
    pub fn lock(&self, selected: &[String], definitions: &Value) -> Result<Vec<u8>> {
        let doc = &self.0;
        let names = |key: &str| {
            doc[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_str().unwrap().to_owned())
                .collect::<BTreeSet<_>>()
        };
        let mut roots = names("required");
        let optional = names("optional");
        let choice = BTreeSet::from_iter(selected.iter().cloned());
        ensure!(
            choice.len() == selected.len()
                && choice.is_subset(&optional)
                && roots.is_disjoint(&optional),
            "invalid recipe selection"
        );
        let mut pins = BTreeMap::new();
        let mut caps = BTreeSet::new();
        for row in doc["packages"].as_array().unwrap() {
            let id = row["id"].as_str().unwrap();
            crate::package_id(id)?;
            let deps = row["dependencies"].as_object().unwrap();
            let pin = Pin {
                id: id.into(),
                version: row["version"].as_str().unwrap().into(),
                kind: row["kind"].as_str().unwrap().into(),
                checksum: row["checksum"].as_str().unwrap().into(),
                source: "path".into(),
                origin: format!("packages/{id}"),
                dependencies: deps.keys().cloned().collect(),
            };
            ensure!(
                pins.insert(id.to_owned(), pin).is_none(),
                "duplicate recipe pin"
            );
            for cap in row["capabilities"].as_array().unwrap() {
                caps.insert(cap.as_str().unwrap().to_owned());
            }
            if let Some(expected) = row.get("settingsSha256") {
                let def = &definitions[id];
                ensure!(
                    def["id"] == id && *expected == hash(def)?,
                    "settings integrity failure"
                );
                let mut layers = vec![];
                if let Some(layer) = doc["defaults"].get(id) {
                    layers.push(layer);
                }
                settings(def, &layers, &[], false)?;
            } else {
                ensure!(doc["defaults"].get(id).is_none(), "missing settings");
            }
        }
        ensure!(
            doc["defaults"]
                .as_object()
                .unwrap()
                .keys()
                .all(|id| pins.contains_key(id)),
            "unknown configuration"
        );
        ensure!(
            caps.is_subset(&profile::KNOWN)
                && caps
                    == doc["requirements"]["capabilities"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_str().unwrap().to_owned())
                        .collect(),
            "capability mismatch"
        );
        for row in doc["packages"].as_array().unwrap() {
            for (id, ver) in row["dependencies"].as_object().unwrap() {
                ensure!(
                    pins.get(id).is_some_and(|p| *ver == p.version),
                    "dependency version conflict"
                );
            }
        }
        let closure = |start: &BTreeSet<String>| -> Result<BTreeSet<String>> {
            let mut todo = start.clone();
            let mut seen = BTreeSet::new();
            while let Some(id) = todo.pop_first() {
                if seen.insert(id.clone()) {
                    todo.extend(
                        pins.get(&id)
                            .context("missing recipe pin")?
                            .dependencies
                            .iter()
                            .cloned(),
                    );
                }
            }
            Ok(seen)
        };
        ensure!(
            closure(&roots)?.is_disjoint(&optional),
            "required to optional edge"
        );
        let make = |rs: &BTreeSet<String>| -> Result<Lock> {
            let ids = closure(rs)?;
            Ok(Lock {
                schema: 1,
                roots: rs
                    .iter()
                    .map(|id| (id.clone(), format!("={}", pins[id].version)))
                    .collect(),
                package: ids.iter().map(|id| pins[id].clone()).collect(),
            })
        };
        let full = make(&roots.union(&optional).cloned().collect())?;
        ensure!(full.package.len() == pins.len(), "unreachable package");
        full.validate()?;
        roots.extend(choice);
        let lock = make(&roots)?;
        if lock.package.is_empty() {
            return Ok(vec![]);
        }
        Ok(toml::to_string(&lock)?.into_bytes())
    }
}

pub fn settings(
    doc: &Value,
    layers: &[&Value],
    secrets: &[String],
    complete: bool,
) -> Result<(Value, Value)> {
    use profile::settings::value;
    schema::check(&schema::SETTINGS, doc, "settings")?;
    let mut fields = BTreeMap::new();
    let mut rules = json!({});
    let mut private = BTreeSet::new();
    let mut values = BTreeMap::new();
    for f in doc["fields"].as_array().unwrap() {
        let key = f["key"].as_str().unwrap();
        ensure!(
            fields.insert(key, f).is_none()
                && doc["groups"].get(f["group"].as_str().unwrap()).is_some(),
            "duplicate key or missing group"
        );
        let kind = &f["kind"];
        let has = |k: &str| f.get(k).is_some();
        if kind == "secret" {
            ensure!(
                f["visibility"] == "server"
                    && f["apply"] == "restart"
                    && ![
                        "default",
                        "visibleIf",
                        "enum",
                        "items",
                        "min",
                        "max",
                        "minLength",
                        "maxLength"
                    ]
                    .into_iter()
                    .any(has),
                "invalid secret field"
            );
            private.insert(key);
            ensure!(
                !complete || f["required"] == false || secrets.iter().any(|v| v == key),
                "missing secret slot"
            );
            continue;
        }
        let min = f["minLength"].as_u64().unwrap_or(0);
        ensure!(
            has("items") == (kind == "array")
                && (!has("enum") || kind == "string")
                && (!(has("min") || has("max")) || kind == "integer" || kind == "number")
                && (!(has("minLength") || has("maxLength")) || kind == "string" || kind == "array")
                && min <= f["maxLength"].as_u64().unwrap_or(1024)
                && (kind != "array" || min <= 128),
            "invalid settings constraints"
        );
        if let Some(test) = f.get("visibleIf") {
            let rule = &rules[test["key"].as_str().unwrap()];
            ensure!(
                rule["visibility"] == "public" && rule["kind"] != "array",
                "invalid visibleIf"
            );
            value(rule, &test["equals"])?;
        }
        let mut rule = json!({});
        for k in [
            "kind",
            "visibility",
            "required",
            "items",
            "enum",
            "min",
            "max",
        ] {
            if has(k) {
                rule[k] = f[k].clone();
            }
        }
        rules[key] = rule;
    }
    ensure!(
        secrets.iter().all(|s| private.contains(s.as_str()))
            && fields
                .keys()
                .all(|k| !fields.keys().any(|o| o.starts_with(&format!("{k}.")))),
        "unknown secret or overlapping key"
    );
    let mut apply = |key: &str, v: &Value| -> Result<()> {
        let f = fields.get(key).context("unknown setting")?;
        ensure!(
            !private.contains(key),
            "secret values must stay in the vault"
        );
        schema::check(
            &schema::SETTINGS["properties"]["fields"]["items"]["properties"]["default"],
            v,
            "setting",
        )?;
        value(&rules[key], v)?;
        if let Some(n) = v
            .as_str()
            .map(|s| s.chars().count())
            .or_else(|| v.as_array().map(Vec::len))
        {
            ensure!(
                (f["minLength"].as_u64().unwrap_or(0)..=f["maxLength"].as_u64().unwrap_or(1024))
                    .contains(&(n as u64)),
                "invalid setting length"
            );
        }
        values.insert(key.to_owned(), v.clone());
        Ok(())
    };
    for (k, f) in &fields {
        if let Some(v) = f.get("default") {
            apply(k, v)?;
        }
    }
    for layer in layers {
        for (k, v) in layer.as_object().context("expected setting layer")? {
            apply(k, v)?;
        }
    }
    let mut output = json!({});
    for (key, v) in values {
        let layer = if rules[&key]["visibility"] == "server" {
            "server"
        } else {
            "defaults"
        };
        output[layer]["version"] = doc["version"].clone();
        let mut node = &mut output[layer]["values"];
        for part in key.split('.') {
            node = &mut node[part];
        }
        *node = v;
    }
    let schema = json!({"version":doc["version"],"rules":rules});
    let mut checked = schema.clone();
    if !complete {
        for r in checked["rules"].as_object_mut().unwrap().values_mut() {
            r["required"] = json!(false);
        }
    }
    let mut map = BTreeMap::from([("rules.json", &checked)]);
    for k in ["defaults", "server"] {
        if let Some(layer) = output.get(k) {
            map.insert(
                if k == "server" {
                    "server.json"
                } else {
                    "defaults.json"
                },
                layer,
            );
        }
    }
    profile::settings::snapshot(map)?;
    Ok((schema, output))
}

/// Build metadata must come from a trusted installer, never a project file.
pub fn inventory(doc: &Value) -> Result<()> {
    schema::check(&schema::INVENTORY, doc, "inventory")?;
    components(doc).map(drop)
}
fn components(doc: &Value) -> Result<BTreeMap<String, Value>> {
    let mut result = BTreeMap::new();
    let mut target = None;
    for r in doc["components"].as_array().unwrap() {
        let id = (&r["channel"], &r["platform"], &r["architecture"]);
        ensure!(
            target.is_none_or(|prev| prev == id) && r["fingerprint"] == FINGERPRINT,
            "incompatible component set"
        );
        target = Some(id);
        ensure!(
            result
                .insert(r["kind"].as_str().unwrap().to_owned(), r.clone())
                .is_none(),
            "duplicate component"
        );
    }
    Ok(result)
}
pub fn discover(
    root: &Path,
    installed: &Value,
    expected_sdk: &str,
) -> Result<(String, String, String)> {
    ensure!(store::safe(root)? && root.is_dir(), "invalid project root");
    let names = ["experience.toml", "forma.toml"]
        .into_iter()
        .map(|name| Ok((name, store::safe(&root.join(name))?)))
        .collect::<Result<Vec<_>>>()?;
    let mut projects = names.into_iter().filter(|(_, v)| *v);
    let name = projects.next().context("missing project")?.0;
    ensure!(
        projects.next().is_none() && !store::safe(&root.join("package.toml"))?,
        "ambiguous project"
    );
    regular(&root.join(name))?;
    let lock = digest(&data(&root.join("forma.lock"), 16 << 20)?);
    inventory(installed)?;
    let set = components(installed)?;
    let client = set.get("client").context("missing_client")?;
    ensure!(
        set.get("sdk")
            .is_some_and(|sdk| sdk["sha256"] == expected_sdk),
        "provision_sdk"
    );
    Ok((
        name.to_string(),
        client["buildId"].as_str().unwrap().to_owned(),
        lock,
    ))
}
pub fn local_development(
    doc: &Value,
    sdk: &str,
    lock: &str,
    project: &str,
    build: &str,
) -> Result<u8> {
    schema::check(&schema::LOCALDEVELOPMENT, doc, "localDevelopment")?;
    ensure!(
        doc["fingerprint"] == FINGERPRINT
            && doc["sdkSha256"] == sdk
            && doc["lockSha256"] == lock
            && doc["project"] == project
            && doc["buildId"] == build,
        "incompatible local session"
    );
    ensure!(
        [
            "developerSupported",
            "developerMode",
            "trustedInstall",
            "authorizedLocalLaunch"
        ]
        .iter()
        .all(|k| doc[*k] == true)
            && doc["remoteSession"] == false,
        "developer launch denied"
    );
    Ok(doc["versions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_u64)
        .max()
        .context("unsupported IPC")? as u8)
}
pub fn provider(registry: &Value, required: &str, configured: &str, available: bool) -> Result<()> {
    schema::check(&schema::PROVIDERS, registry, "providers")?;
    for p in registry["providers"].as_object().unwrap().values() {
        ensure!(
            !p["audience"].as_str().unwrap().trim().is_empty(),
            "invalid audience"
        );
        for k in ["issuer", "keys"] {
            let mut path = p[k]
                .as_str()
                .unwrap()
                .trim_start_matches("https://")
                .split('/');
            ensure!(
                valid_host(path.next().unwrap()) && !path.any(|v| matches!(v, "." | "..")),
                "invalid provider origin"
            );
        }
    }
    ensure!(
        available && configured == required && registry["providers"].get(required).is_some(),
        "authentication_unavailable"
    );
    Ok(())
}
/// Audit an exported snapshot only. Native owns all moderation writes.
pub fn moderation(doc: &Value, profile: &str, now: u64) -> Result<()> {
    schema::check(&schema::MODERATION, doc, "moderation")?;
    let records = doc["records"].as_array().unwrap();
    ensure!(
        doc["profile"] == profile && doc["generation"] == records.len(),
        "corrupt moderation"
    );
    let mut seen = BTreeSet::new();
    let mut previous = 0;
    let mut bans = BTreeMap::new();
    for r in records {
        let at = r["atMs"].as_u64().unwrap();
        let end = r["untilMs"].as_u64().unwrap();
        let id = r["player"].as_str().unwrap();
        ensure!(
            (previous..=now).contains(&at)
                && seen.insert(r["id"].as_str().unwrap())
                && !r["reason"].as_str().unwrap().trim().is_empty(),
            "invalid moderation record"
        );
        previous = at;
        if r["action"] == "ban" {
            ensure!(
                end == 0 || (at + 1..=at + 3155760000000).contains(&end),
                "invalid ban duration"
            );
            bans.insert(id, end);
        } else {
            ensure!(
                end == 0
                    && (r["action"] != "unban"
                        || bans.remove(id).is_some_and(|t| t == 0 || t > at)),
                "invalid moderation transition"
            );
        }
    }
    Ok(())
}
pub fn profile_digest(p: &Profile) -> Result<String> {
    let checked = p.read_only()?;
    let mut pins = json!({"server.toml":checked.digest});
    if checked.config["experience"] == "experience" {
        for path in ["experience/experience.toml", "experience/forma.lock"] {
            pins[path] = json!(digest(&data(&p.path().join(path), 1 << 20)?));
        }
    }
    ensure!(p.read_only()?.digest == checked.digest, "profile changed");
    hash(&pins)
}
pub struct Inputs<'a> {
    pub inventory: &'a Value,
    pub recipe: &'a Recipe,
    pub definitions: &'a Value,
    pub lock: &'a [u8],
    pub approved: &'a [Value],
    pub available: u64,
    pub profile_digest: &'a str,
    pub import_digest: Option<&'a str>,
}
/// Validate a proposal. The returned inventory is only a candidate until
/// independent, authenticated health verification and atomic commit.
pub fn plan(doc: &Value, i: &Inputs<'_>) -> Result<Value> {
    inventory(i.inventory)?;
    schema::check(&schema::PLAN, doc, "plan")?;
    let mut merged = components(i.inventory)?;
    let changes = components(doc)?;
    ensure!(
        ["cli", "manager", "server"]
            .iter()
            .all(|k| changes.contains_key(*k))
            && changes.values().all(|r| i.approved.contains(r)),
        "unapproved component"
    );
    let recipe = &i.recipe.0;
    ensure!(
        doc["profileSha256"] == i.profile_digest
            && recipe["importSha256"].as_str() == i.import_digest,
        "profile integrity"
    );
    ensure!(
        doc["inventorySha256"] == hash(i.inventory)?
            && doc["recipeSha256"] == hash(recipe)?
            && doc["lockSha256"] == digest(i.lock),
        "deployment integrity"
    );
    let selected: Vec<String> = serde_json::from_value(doc["selected"].clone())?;
    ensure!(
        i.recipe.lock(&selected, i.definitions)? == i.lock,
        "lock mismatch"
    );
    let name = doc["profile"].as_str().unwrap();
    let prior = i.inventory["profiles"].get(name);
    ensure!(
        (doc["action"] == "update") == prior.is_some()
            && (doc["action"] == "import") == (recipe["source"] == "import")
            && recipe.get("upgrade").is_some() == prior.is_some()
            && prior.is_none_or(|v| recipe["upgrade"]["previousSha256"] == *v),
        "conflicting profile"
    );
    ensure!(
        (recipe["requirements"]["freeBytes"].as_u64().unwrap()..=i.available)
            .contains(&doc["freeBytes"].as_u64().unwrap()),
        "insufficient storage"
    );
    merged.extend(changes);
    let mut next = i.inventory.clone();
    next["generation"] = json!(i.inventory["generation"].as_u64().unwrap() + 1);
    next["components"] = json!(merged.into_values().collect::<Vec<_>>());
    next["profiles"][name] = doc["profileSha256"].clone();
    inventory(&next)?;
    Ok(next)
}
const PHASES: [&str; 7] = [
    "validate", "acquire", "verify", "stage", "activate", "health", "commit",
];
pub fn outcome(
    plan: &Value,
    before: &Value,
    after: &Value,
    events: &[Value],
    result: &Value,
) -> Result<()> {
    schema::check(&schema::PLAN, plan, "plan")?;
    schema::check(&schema::RESULT, result, "result")?;
    inventory(before)?;
    inventory(after)?;
    ensure!(
        (1..=7).contains(&events.len()) && result["transaction"] == plan["transaction"],
        "wrong transaction"
    );
    for (idx, event) in events.iter().enumerate() {
        schema::check(&schema::PROGRESS, event, "progress")?;
        ensure!(
            event["sequence"] == idx + 1
                && event["transaction"] == plan["transaction"]
                && event["phase"] == PHASES[idx],
            "invalid sequence"
        );
    }
    let ok = result["status"] == "installed";
    ensure!(
        ok == (result["code"] == "ok")
            && (!ok || events.len() == 7)
            && (result["rollback"] == "unneeded") == (ok || events.len() < 5),
        "invalid result"
    );
    ensure!(
        result["recoverable"]
            == (result["rollback"] != "failed"
                && matches!(
                    result["code"].as_str(),
                    Some("storage" | "interrupted" | "unhealthy")
                )),
        "invalid recovery"
    );
    ensure!(
        result["inventorySha256"] == hash(if ok { after } else { before })?,
        "inventory mismatch"
    );
    Ok(())
}

#[test]
fn sdk_deployment() -> Result<()> {
    let Some(root) = std::env::var_os("FORMA_SDK_EXTRACTED") else {
        return Ok(());
    };
    let base = Path::new(&root).join("fixtures/server/deployment");
    let read = |name: &str| document(&fs::read(base.join(format!("{name}.json")))?);
    assert_eq!(
        String::from_utf8(encoded(&json!([1, 1.0, 1e-5, 1e16, "ë"]))?)?,
        "[\n  1,\n  1.0,\n  1e-05,\n  1e+16,\n  \"\\u00eb\"\n]\n"
    );
    let registry = read("../providers")?;
    provider(&registry, "example", "example", true)?;
    assert!(provider(&registry, "example", "example", false).is_err());
    let records = read("../moderation")?;
    moderation(&records, "verified", 1000)?;
    assert!(moderation(&records, "verified", 999).is_err());
    let recipe = Recipe::local(&fs::read(base.join("recipe.json"))?)?;
    let defs = json!({"demo.voting":read("settings")?});
    let lock = fs::read(base.join("voting.lock"))?;
    assert_eq!(
        String::from_utf8(recipe.lock(&[], &defs)?)?,
        String::from_utf8(lock.clone())?
    );
    let before = read("inventory")?;
    let doc = read("plan")?;
    let mut inputs = Inputs {
        inventory: &before,
        recipe: &recipe,
        definitions: &defs,
        lock: &lock,
        approved: doc["components"].as_array().unwrap(),
        available: 65536,
        profile_digest: doc["profileSha256"].as_str().unwrap(),
        import_digest: None,
    };
    let after = plan(&doc, &inputs)?;
    let tx = read("transaction")?;
    assert_eq!(after, tx["installed"]);
    let events = tx["events"].as_array().unwrap();
    outcome(&doc, &before, &after, events, &read("result")?)?;
    assert!(outcome(&doc, &before, &after, &events[1..], &read("result")?).is_err());
    struct Harness {
        healthy: bool,
        rollback: bool,
    }
    impl Installer for Harness {
        fn acquire(&mut self, _: &Value) -> Result<()> {
            Ok(())
        }
        fn verify(&mut self, _: &Value) -> Result<()> {
            Ok(())
        }
        fn stage(&mut self, _: &Value) -> Result<()> {
            Ok(())
        }
        fn activate(&mut self, _: &Value) -> Result<()> {
            Ok(())
        }
        fn health(&mut self, _: &Value) -> Result<()> {
            ensure!(self.healthy, "unavailable");
            Ok(())
        }
        fn discard(&mut self, _: &Value, restore: bool) -> Result<()> {
            assert!(restore);
            ensure!(self.rollback, "failed rollback");
            Ok(())
        }
    }
    let tmp = tempfile::tempdir()?;
    for (ok, restore, expected) in [
        (true, true, "unneeded"),
        (false, true, "restored"),
        (false, false, "failed"),
    ] {
        let root = tmp.path().join(expected);
        let mut backend = Harness {
            healthy: ok,
            rollback: restore,
        };
        let result = provision(&root, &doc, &inputs, &mut backend)?;
        assert_eq!(result["rollback"], expected);
        assert_eq!(root.join("pending.json").exists(), !restore);
        assert_eq!(root.join("inventory.json").exists(), ok);
        assert!(provision(&root, &doc, &inputs, &mut backend).is_err());
    }
    for (category, invalid) in read("rejected")?.as_object().unwrap() {
        assert!(
            Recipe::local(&encoded(invalid)?)
                .and_then(|r| r.lock(&[], &defs))
                .is_err(),
            "{category}"
        );
    }
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let key = Ed25519KeyPair::from_pkcs8(
        Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new())
            .unwrap()
            .as_ref(),
    )
    .unwrap();
    let greybox = Recipe::local(&fs::read(base.join("greybox.json"))?)?;
    let echo = Project::load(&base.join("../two-player/experience/packages/echo"))?;
    let mut demo = read("multiple")?;
    let echo_row = demo["packages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "demo.echo")
        .unwrap()
        .clone();
    demo["packages"] = json!([echo_row]);
    demo["required"] = json!(["demo.echo"]);
    demo["optional"] = json!([]);
    demo["defaults"] = json!({});
    demo["requirements"]["capabilities"] = demo["packages"][0]["capabilities"].clone();
    let echo_recipe = Recipe::local(&encoded(&demo)?)?;
    let projects = BTreeMap::from([("demo.echo".to_owned(), echo)]);
    assert!(greybox.stage(tmp.path(), &[], &defs, &projects)?.is_none());
    let tree = echo_recipe
        .stage(tmp.path(), &[], &defs, &projects)?
        .unwrap();
    assert!(
        tree.path()
            .join("resources/demo.echo/package.toml")
            .is_file()
    );
    assert_eq!(
        fs::read(tree.path().join("forma.lock"))?,
        echo_recipe.lock(&[], &defs)?
    );
    let public = key.public_key().as_ref();
    let owner = digest(public);
    let owners = json!({"demo.echo":{"channel":"engineering","publisher":owner}});
    Project::load(&base.join("../two-player/experience/packages/echo"))?.build_split(tmp.path())?;
    for role in ["full", "server", "client"] {
        let suffix = if role == "full" {
            String::new()
        } else {
            format!("-{role}")
        };
        let bytes = fs::read(
            tmp.path()
                .join(format!("dist/demo.echo-1.0.0{suffix}.forma")),
        )?;
        let raw = encoded(
            &json!({"schema":1,"kind":"forma-publisher","framework":"1.0.0","fingerprint":FINGERPRINT,"publisher":owner,"channel":"engineering","package":"demo.echo","version":"1.0.0","role":role,"sha256":digest(&bytes)}),
        )?;
        let sig = encoded(
            &json!({"schema":1,"algorithm":"Ed25519","key_id":owner,"signature":STANDARD.encode(key.sign(&raw).as_ref())}),
        )?;
        verify_package(&raw, &sig, &bytes, public, &owners, "engineering", role)?;
        assert!(
            verify_package(
                &raw,
                &sig,
                &bytes,
                public,
                &json!({"demo":owners["demo.echo"]}),
                "engineering",
                role
            )
            .is_err()
        );
        assert!(
            verify_package(
                &raw,
                &sig,
                &bytes[1..],
                public,
                &owners,
                "engineering",
                role
            )
            .is_err()
        );
    }
    inputs.available = 1;
    assert!(plan(&doc, &inputs).is_err());
    let mut local = read("localDevelopment")?;
    let check = |v: &Value| {
        local_development(
            v,
            v["sdkSha256"].as_str().unwrap(),
            &digest(&lock),
            "experience.toml",
            "fixture.client",
        )
    };
    assert_eq!(check(&local)?, 2);
    local["remoteSession"] = json!(true);
    assert!(check(&local).is_err());
    Ok(())
}

/// The caller supplies authenticated artifacts and the actual native controller.
/// Each operation is synchronous and must check its deadline. Staging reserves
/// space and captures rollback data. Activation drains affected instances.
/// Health must establish the new identity and authenticated readiness.
pub trait Installer {
    fn acquire(&mut self, plan: &Value) -> Result<()>;
    fn verify(&mut self, plan: &Value) -> Result<()>;
    fn stage(&mut self, plan: &Value) -> Result<()>;
    fn activate(&mut self, plan: &Value) -> Result<()>;
    fn health(&mut self, plan: &Value) -> Result<()>;
    /// Discard staging and, if activation began, restore and verify the snapshot.
    fn discard(&mut self, plan: &Value, restore: bool) -> Result<()>;
}

/// Execute an explicitly approved plan under a private installation root.
/// An unresolved journal blocks every subsequent transaction until the
/// operator reconciles the recorded plan, inventory and live instance.
pub fn provision(
    root: &Path,
    doc: &Value,
    inputs: &Inputs<'_>,
    backend: &mut impl Installer,
) -> Result<Value> {
    dir(root)?;
    let _exclusive = guard(&root.join("deployment.guard"))?;
    let pending = root.join("pending.json");
    ensure!(
        !store::safe(&pending)?,
        "interrupted deployment or failed rollback. Reconcile inventory and live identity before retry"
    );
    let installed = root.join("inventory.json");
    let current = || -> Result<Value> {
        if store::safe(&installed)? {
            document(&data(&installed, 4 << 20)?)
        } else {
            Ok(json!({"schema":1,"generation":0,"profiles":{},"components":[]}))
        }
    };
    ensure!(current()? == *inputs.inventory, "inventory changed");
    let next = plan(doc, inputs)?;
    let id = doc["transaction"].as_str().unwrap();
    let receipt = root.join(format!("{id}.result.json"));
    ensure!(!store::safe(&receipt)?, "transaction already used");
    let mut events = vec![];
    let mut code = "ok";
    let mut rollback = "unneeded";
    for (index, phase) in PHASES.iter().enumerate() {
        let event = json!({"schema":1,"transaction":id,"sequence":index+1,"phase":phase});
        schema::check(&schema::PROGRESS, &event, "progress")?;
        events.push(event);
        let journal = json!({"plan":doc,"events":events,"previous":inputs.inventory,"next":next});
        if store::atomic(&pending, &encoded(&journal)?).is_err() {
            events.pop();
            if events.is_empty() {
                bail!("cannot start deployment journal")
            }
            code = "storage";
            break;
        }
        let (step, reason) = match *phase {
            "validate" => (
                storage(root).and_then(|free| {
                    ensure!(
                        free >= doc["freeBytes"].as_u64().unwrap(),
                        "insufficient storage"
                    );
                    Ok(())
                }),
                "storage",
            ),
            "acquire" => (backend.acquire(doc), "interrupted"),
            "verify" => (backend.verify(doc), "integrity"),
            "stage" => (backend.stage(doc), "storage"),
            "activate" => (backend.activate(doc), "conflict"),
            "health" => (backend.health(doc), "unhealthy"),
            "commit" => {
                if current().is_ok_and(|v| v == *inputs.inventory) {
                    (store::atomic(&installed, &encoded(&next)?), "storage")
                } else {
                    (Err(anyhow::anyhow!("inventory changed")), "conflict")
                }
            }
            _ => unreachable!(),
        };
        if step.is_err() {
            code = reason;
            break;
        }
    }
    let ok = code == "ok";
    if !ok {
        let restore = events.len() >= 5;
        if backend.discard(doc, restore).is_err() {
            ensure!(
                restore,
                "failed to discard staging. Installation quarantined"
            );
            rollback = "failed";
        } else if restore {
            rollback = "restored"
        }
    }
    let result = json!({"schema":1,"transaction":id,"status":if ok{"installed"}else{"failed"},"code":code,
        "rollback":rollback,"recoverable":rollback!="failed"&&matches!(code,"storage"|"interrupted"|"unhealthy"),
        "inventorySha256":hash(if ok{&next}else{inputs.inventory})?});
    outcome(doc, inputs.inventory, &next, &events, &result)?;
    store::atomic(
        &receipt,
        &encoded(&json!({"events":events,"result":result}))?,
    )?;
    if rollback != "failed" {
        fs::remove_file(pending)?;
    }
    Ok(result)
}
