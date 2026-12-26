#[path = "support/publisher.rs"]
mod publisher;
use publisher::{MANIFEST, SCRIPT};
// These CLI tests never enable network access. The authenticated workflow
// runs separately with loopback-only endpoints in the library's unit tests.
use serde_json::Value;
use std::{fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};

fn sample() -> TempDir {
    let dir = tempdir().unwrap();
    fs::create_dir(dir.path().join("client")).unwrap();
    fs::write(dir.path().join("client/main.lua"), SCRIPT).unwrap();
    fs::write(dir.path().join("package.toml"), MANIFEST).unwrap();
    dir
}
fn local(dir: &Path, flags: &[&str], ok: bool) -> Value {
    let result = Command::new(env!("CARGO_BIN_EXE_forma"))
        .current_dir(dir)
        .args(["publish", "--offline", "--json"])
        .args(flags)
        .env_remove("FORMA_GITHUB_TOKEN")
        .output()
        .unwrap();
    assert_eq!(
        result.status.success(),
        ok,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn local_preview_ignores_dist_and_discovers_ancestors() {
    let dir = sample();
    let path = dir.path();
    fs::create_dir(path.join("dist")).unwrap();
    let stale = path.join("dist/test.inventory-1.0.0.forma");
    fs::write(&stale, "stale").unwrap();
    let single = local(&path.join("client"), &["--dry-run"], true);
    let multi = local(
        path,
        &[".", "--dry-run", "--monorepo", "--non-interactive"],
        true,
    );
    assert_eq!(single["tag"], "v1.0.0");
    assert_eq!(multi["tag"], "test.inventory-v1.0.0");
    assert_eq!(single["sha256"], multi["sha256"]);
    assert_eq!(single["remote_checks"], false);
    assert_eq!(fs::read_to_string(stale).unwrap(), "stale");
    assert!(!path.join(".forma").exists());
}

#[test]
fn publishing_rejects_invalid_inputs_and_sensitive_files() {
    let dir = sample();
    for bad in [
        MANIFEST.replace("Local publication test fixture", " "),
        MANIFEST.replace("github.com", "other.example"),
        MANIFEST.replace(
            "example-owner/fixture-inventory",
            "example-owner/../unexpected",
        ),
        format!("{MANIFEST}\n[dependencies]\n\"other.package\"={{path='../other'}}"),
    ] {
        fs::write(dir.path().join("package.toml"), bad).unwrap();
        assert!(local(dir.path(), &["--dry-run"], false)["error"].is_string());
    }
    fs::write(dir.path().join("package.toml"), MANIFEST).unwrap();
    fs::write(
        dir.path().join("client/main.lua"),
        "-----BEGIN PRIVATE KEY-----",
    )
    .unwrap();
    let result = local(dir.path(), &["--dry-run"], false);
    assert!(!result.to_string().contains("PRIVATE KEY"));
    assert!(result["error"].as_str().unwrap().contains("credential"));
}

#[test]
fn offline_cannot_authorize_remote_writes() {
    let dir = sample();
    local(dir.path(), &["--resume", "--yes"], false);
    local(dir.path(), &["status", "test.inventory@1.0.0"], false);
    assert!(!dir.path().join(".forma").exists());
}
