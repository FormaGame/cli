use std::{fs, path::Path};
#[path = "publisher.rs"]
mod publisher;
pub fn build(root: &Path) -> String {
    fs::create_dir_all(root.join("client")).unwrap();
    fs::write(root.join("client/main.lua"), publisher::SCRIPT).unwrap();
    fs::write(root.join("package.toml"), publisher::MANIFEST).unwrap();
    forma::archive::Project::load(root)
        .unwrap()
        .build(root)
        .unwrap();
    record(root, publisher::MANIFEST, "1.0.0")
}

pub fn record(root: &Path, manifest: &str, version: &str) -> String {
    let file = format!("test.inventory-{version}.forma");
    let data = fs::read(root.join("dist").join(&file)).unwrap();
    crate::registry::record(
        manifest,
        &data,
        &format!(
            "https://github.com/example-owner/fixture-inventory/releases/download/v{version}/{file}"
        ),
    )
}
