#[path = "support/registry.rs"]
mod registry;
use forma::{archive::Project, manifest, package_id};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};

use registry::sports::SOURCE;
const FILE: &str = "dist/test.vehicles.sports-1.0.0.forma";

fn sample() -> TempDir {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("client")).unwrap();
    fs::write(root.join("client/main.lua"), registry::sports::SCRIPT).unwrap();
    fs::write(root.join("package.toml"), SOURCE).unwrap();
    dir
}

fn build(root: &Path) -> Vec<u8> {
    Project::load(root).unwrap().build(root).unwrap();
    fs::read(root.join(FILE)).unwrap()
}

#[test]
fn reproducible_and_bound_to_registry_example() {
    let a = sample();
    let b = sample();
    for file in ["notes.tmp", ".env", "secret.key", "credentials.json"] {
        fs::write(b.path().join("client").join(file), "ignored").unwrap();
    }
    let bytes = build(a.path());
    assert_eq!(bytes, build(b.path()));
    assert_eq!(bytes, build(a.path()));
    let hash = format!("{:x}", Sha256::digest(&bytes));
    // Keep an independent baseline for changes to the archive encoding.
    assert_eq!(
        hash,
        "a7d06145553c8039b8906d70c1907841e60cdc91c17224728377c91a3e0221e1"
    );
    assert_eq!(
        fs::read_to_string(a.path().join(FILE).with_extension("sha256")).unwrap(),
        format!("{hash}  test.vehicles.sports-1.0.0.forma\n")
    );
    let project = Project::inspect(&a.path().join(FILE)).unwrap();
    assert_eq!(project.names().count(), 2);
    let p = &project.manifest().package;
    let owner = package_id(&p.id).unwrap();
    let root = tempdir().unwrap();
    registry::seed(root.path());
    let read = |file: String| {
        toml::from_str::<toml::Value>(
            &fs::read_to_string(root.path().join(format!("{file}.toml"))).unwrap(),
        )
        .unwrap()
    };
    let config = read("registry".into());
    assert_eq!(config["policy"]["immutable_versions"].as_bool(), Some(true));
    let ns = read(format!("namespaces/{owner}"));
    assert_eq!(ns["namespace"]["id"].as_str(), Some(owner));
    let record = read(format!("packages/{}", p.id.replace('.', "/")));
    assert_eq!(record["package"]["namespace"].as_str(), Some(owner));
    assert_eq!(record["package"]["id"].as_str(), Some(p.id.as_str()));
    let version = &record["versions"][&p.version];
    assert_eq!(
        version["publisher"].as_str().unwrap(),
        format!("github:{}", ns["owner"]["account_id"].as_str().unwrap())
    );
    assert_eq!(version["size"].as_integer(), Some(bytes.len() as i64));
    assert_eq!(version["sha256"].as_str(), Some(hash.as_str()));
    assert_eq!(
        version["dependencies"],
        toml::Value::try_from(&project.manifest().dependencies).unwrap()
    );
}

#[test]
fn rejects_bad_declarations() {
    for (from, to) in [
        ("schema = 1", "schema = 2"),
        ("1.0.0", "01.0.0"),
        ("acme.physics", "Acme.physics"),
        ("acme.physics", "test.vehicles.sports"),
        ("~1.2.0", "latest"),
        (
            "https://example.org/docs",
            "https://user:password@example.org/docs",
        ),
        ("resource", "unknown"),
    ] {
        assert!(
            manifest::parse(SOURCE.replace(from, to).as_bytes()).is_err(),
            "{to}"
        );
    }
    assert!(manifest::parse(SOURCE.replace("1.0.0", "1.0.0-rc.1").as_bytes()).is_ok());
}

#[test]
fn enforces_script_selection_and_paths() {
    for path in [
        "../a",
        "/a",
        "a\\b",
        "C:/a",
        "dir/con.txt",
        "a//b",
        "a/..",
        "./a",
    ] {
        assert!(manifest::safe_path(path).is_err());
    }
    let a = sample();
    for source in [
        SOURCE.replace("client/**", "server/**"),
        SOURCE.replace("main.lua", "missing.lua"),
        SOURCE.replace("client/main.lua", "../main.lua"),
    ] {
        fs::write(a.path().join("package.toml"), source).unwrap();
        assert!(Project::load(a.path()).is_err());
    }
}

#[test]
fn rejects_corruption() {
    let a = sample();
    let mut bytes = build(a.path());
    bytes[50] ^= 1;
    fs::write(a.path().join(FILE), bytes).unwrap();
    assert!(Project::inspect(&a.path().join(FILE)).is_err());
}

#[cfg(unix)]
#[test]
fn rejects_links() {
    let a = sample();
    std::os::unix::fs::symlink("../package.toml", a.path().join("client/link")).unwrap();
    assert!(Project::load(a.path()).is_err());
}

#[test]
fn local_cli() {
    let d = tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_forma"))
            .current_dir(d.path())
            .env("FORMA_DATA_DIR", d.path().join(".test-data"))
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    };
    let new = ["new", "inventory", "--namespace", "test"];
    assert!(run(&new));
    assert!(!run(&new));
    assert!(!run(&["new", "../bad", "--namespace", "x"]));
    assert!(run(&["validate", "inventory"]));
    assert!(run(&["build", "inventory"]));
    assert!(run(&[
        "inspect",
        "inventory/dist/test.inventory-1.0.0.forma"
    ]));
}

#[cfg(unix)]
#[test]
fn refuses_redirected_output() {
    let a = sample();
    let other = tempdir().unwrap();
    std::os::unix::fs::symlink(other.path(), a.path().join("dist")).unwrap();
    assert!(Project::load(a.path()).unwrap().build(a.path()).is_err());
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
}

#[test]
fn require_included_media() {
    let a = sample();
    let source = SOURCE.replace(
        "[scripts]",
        "icon = 'client/icon.png'\nscreenshots = ['client/car.png']\n[scripts]",
    );
    fs::write(a.path().join("package.toml"), source).unwrap();
    for path in ["client/icon.png", "client/car.png"] {
        assert!(Project::load(a.path()).is_err());
        fs::write(a.path().join(path), []).unwrap();
    }
    assert!(Project::load(a.path()).is_ok());
}

#[test]
fn distribution_files_and_build_secrets_are_checked_before_output() {
    let dir = sample();
    let root = dir.path();
    fs::write(
        root.join("package.toml"),
        format!("{SOURCE}\n[distribution]\nclient=['client/missing.png']\n"),
    )
    .unwrap();
    assert!(Project::load(root).is_err());
    fs::write(root.join("package.toml"), SOURCE).unwrap();
    fs::write(root.join("client/main.lua"), "-- forma_mock_example").unwrap();
    assert!(Project::load(root).unwrap().build(root).is_err());
    assert!(!root.join(FILE).exists());
}
