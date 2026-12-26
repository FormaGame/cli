use sha2::{Digest, Sha256};
use std::{fs, path::Path};
#[path = "identity.rs"]
pub mod identity;
#[path = "sports.rs"]
pub mod sports;
pub fn seed(root: &Path) {
    fs::create_dir_all(root.join("namespaces")).unwrap();
    fs::create_dir_all(root.join("packages/test/vehicles")).unwrap();
    for (name, text) in [
        ("registry.toml", identity::CONFIG),
        ("namespaces/test.toml", identity::RECORD),
        ("namespaces.toml", "schema=1\nnamespaces=['test']"),
        (
            "search.toml",
            r#"schema=1
[[packages]]
id="test.vehicles.sports"
name="Sports Cars"
description="Local compatibility sample"
type="resource"
latest="1.0.0"
status="active"
"#,
        ),
    ] {
        fs::write(root.join(name), text).unwrap();
    }
    let src = tempfile::tempdir().unwrap();
    fs::create_dir(src.path().join("client")).unwrap();
    fs::write(src.path().join("package.toml"), sports::SOURCE).unwrap();
    fs::write(src.path().join("client/main.lua"), sports::SCRIPT).unwrap();
    forma::archive::Project::load(src.path())
        .unwrap()
        .build(src.path())
        .unwrap();
    let data = fs::read(src.path().join("dist/test.vehicles.sports-1.0.0.forma")).unwrap();
    let release = record(
        sports::SOURCE,
        &data,
        "https://example.org/test.vehicles.sports-1.0.0.forma",
    );
    fs::write(root.join("packages/test/vehicles/sports.toml"), release).unwrap();
}

// Assemble registry metadata independently of the publisher implementation.
pub fn record(manifest: &str, bytes: &[u8], url: &str) -> String {
    let source: toml::Value = toml::from_str(manifest).unwrap();
    let p = &source["package"];
    let id = p["id"].as_str().unwrap();
    let version = p["version"].as_str().unwrap();
    let mut doc = toml_edit::DocumentMut::new();
    doc["schema"] = toml_edit::value(1);
    let mut package = toml_edit::Table::new();
    package["namespace"] = toml_edit::value(id.split('.').next().unwrap());
    package["status"] = toml_edit::value("active");
    for key in ["id", "type", "name", "description", "repository", "license"] {
        package[key] = toml_edit::value(p[key].as_str().unwrap());
    }
    doc["package"] = toml_edit::Item::Table(package);
    let mut entry = toml_edit::Table::new();
    entry["url"] = toml_edit::value(url);
    entry["size"] = toml_edit::value(bytes.len() as i64);
    entry["sha256"] = toml_edit::value(format!("{:x}", Sha256::digest(bytes)));
    entry["manifest_schema"] = toml_edit::value(1);
    entry["yanked"] = toml_edit::value(false);
    entry["publisher"] = toml_edit::value("github:12345678");
    entry["published_at"] = toml_edit::value(
        "2026-01-01T00:00:00Z"
            .parse::<toml_edit::Datetime>()
            .unwrap(),
    );
    entry["runtime"] = toml_edit::value(p["runtime"].as_str().unwrap());
    entry["capabilities"] = toml_edit::value(
        p["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<toml_edit::Array>(),
    );
    let mut deps = toml_edit::Table::new();
    if let Some(table) = source.get("dependencies") {
        for (key, v) in table.as_table().unwrap() {
            deps[key] = toml_edit::value(v.as_str().unwrap());
        }
    }
    entry["dependencies"] = toml_edit::Item::Table(deps);
    doc["versions"] = toml_edit::Item::Table(toml_edit::Table::new());
    doc["versions"][version] = toml_edit::Item::Table(entry);
    doc.to_string()
}
