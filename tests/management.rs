use std::{fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};

struct App(TempDir);
impl App {
    fn new() -> Self {
        let a = Self(tempdir().unwrap());
        a.ok(&["init"]);
        a
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).unwrap()
    }
    fn run(&self, args: &[&str], success: bool) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_forma"))
            .current_dir(self.root())
            .env("FORMA_DATA_DIR", self.root().join(".test-data"))
            .args(args)
            .output()
            .unwrap();
        let result = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.success(), success, "{args:?}: {result}");
        assert!(!result.contains("panicked"), "{result}");
        result
    }
    fn ok(&self, args: &[&str]) -> String {
        self.run(args, true)
    }
    fn fail(&self, args: &[&str]) -> String {
        self.run(args, false)
    }
    fn pkg(&self, id: &str, version: &str, deps: &str) {
        self.write(
            &format!("packages/{id}-{version}/package.toml"),
            format!(
                r#"schema=1
[package]
id="{id}"
name="sample"
version="{version}"
type="resource"
[dependencies]
{deps}
"#
            ),
        )
    }
}

#[test]
fn bundled_graph_and_pruning() {
    let a = App::new();
    a.write(
        "experience.toml",
        "schema=1\n[dependencies]\n'studio.roleplay'='^1'\n'studio.chat'='^1'\n",
    );
    for (name, kind, deps) in [
        ("Chat", "resource", vec!["common"]),
        ("Common", "resource", vec![]),
        ("Inventory", "resource", vec!["common"]),
        ("Roleplay", "bundle", vec!["chat", "inventory"]),
    ] {
        let id = name.to_lowercase();
        let mut manifest = format!(
            r#"schema = 1

[package]
id = "studio.{id}"
name = "{name}"
type = "{kind}"
version = "1.0.0"

[dependencies]
"#
        );
        for dep in deps {
            manifest.push_str(&format!("\"studio.{dep}\" = \"^1\"\n"));
        }
        a.write(&format!("packages/{id}/package.toml"), manifest);
    }
    a.ok(&["install", "--offline"]);
    // Preserve the original byte-for-byte lockfile compatibility check.
    use sha2::{Digest, Sha256};
    assert_eq!(
        format!("{:x}", Sha256::digest(a.read("forma.lock"))),
        "c5a68f6558cbc61176f1d0ffcb29d6778c910855958cf3b25cf168015092750b"
    );
    assert_eq!(fs::read_dir(a.root().join("resources")).unwrap().count(), 3);
    assert!(!a.root().join("resources/studio.roleplay").exists());
    assert_eq!(a.ok(&["tree"]).matches("studio.common@").count(), 1);
    a.ok(&["remove", "studio.roleplay"]);
    assert!(!a.root().join("resources/studio.inventory").exists());
    assert!(a.root().join("resources/studio.common").exists());
    a.ok(&["remove", "studio.chat"]);
    assert_eq!(fs::read_dir(a.root().join("resources")).unwrap().count(), 0);
}

#[test]
fn pins_modes_and_prereleases() {
    let a = App::new();
    a.fail(&["install", "--locked"]);
    a.fail(&["install", "--frozen"]);
    a.pkg("a.lib", "1.0.0", "");
    a.pkg("a.lib", "2.0.0-alpha.1", "");
    a.ok(&["add", "a.lib"]);
    let before = a.read("forma.lock");
    assert!(before.contains("1.0.0"));
    a.pkg("a.lib", "1.1.0", "");
    for mode in ["--locked", "--offline", "--frozen"] {
        a.ok(&["install", mode]);
        assert_eq!(a.read("forma.lock"), before);
    }
    a.write(
        "experience.toml",
        "schema=1\n[dependencies]\n\"a.lib\"=\"=1.1.0\"\n",
    );
    a.fail(&["install", "--locked"]);
    a.fail(&["install", "--frozen"]);
    assert_eq!(a.read("forma.lock"), before);
    a.ok(&["install", "--offline"]);
    assert!(a.read("forma.lock").contains("1.1.0"));
    a.ok(&["add", "a.lib@2.0.0-alpha.1"]);
    assert!(a.read("experience.toml").contains("=2.0.0-alpha.1"));
}

#[test]
fn backtracks_conflicts_and_cycles() {
    let a = App::new();
    a.pkg("a.root", "2.0.0", "\"a.leaf\"='^2'");
    a.pkg("a.root", "1.0.0", "\"a.leaf\"='^1'");
    a.pkg("a.leaf", "1.0.0", "");
    a.ok(&["add", "a.root"]);
    assert!(a.ok(&["tree"]).contains("a.root@1.0.0"));
    a.pkg("b.other", "1.0.0", "\"a.leaf\"='^2'");
    a.write(
        "experience.toml",
        "schema=1\n[dependencies]\n\"a.root\"='^1'\n",
    );
    let before = a.read("experience.toml");
    let err = a.fail(&["add", "b.other"]);
    assert!(err.contains("a.root") && err.contains("b.other"), "{err}");
    a.pkg("c.one", "1.0.0", "\"c.two\"='*'");
    a.pkg("c.two", "1.0.0", "\"c.one\"='*'");
    assert!(a.fail(&["add", "c.one"]).contains("cycle"));
    assert_eq!(before, a.read("experience.toml"));
}

#[test]
fn paths_archives_and_identity() {
    let a = App::new();
    a.ok(&["new", "kit", "--namespace", "x", "--type", "bundle"]);
    a.ok(&["build", "kit"]);
    a.ok(&["add", "kit/dist/x.kit-1.0.0.forma"]);
    a.ok(&["new", "car", "--namespace", "x"]);
    a.ok(&["add", "./car"]);
    a.write("car/client/main.lua", "error('never run')");
    assert!(a.fail(&["install"]).contains("checksum"));
    a.ok(&["add", "./car"]);
    assert_eq!(
        a.read("resources/x.car/client/main.lua"),
        "error('never run')"
    );
    let before = a.read("forma.lock");
    a.write("resources/x.car/untracked", "keep");
    a.fail(&["remove", "x.car"]);
    assert_eq!(before, a.read("forma.lock"));
    assert_eq!(a.read("resources/x.car/untracked"), "keep");
    a.write(
        "experience.toml",
        "schema=1\n[sources]\n\"wrong.id\"='./car'\n[dependencies]\n\"wrong.id\"='*'",
    );
    assert!(a.fail(&["install"]).contains("expected wrong.id"));
}

#[test]
fn interrupted_commit_recovers_before_read() {
    let a = App::new();
    a.pkg("a.lib", "1.0.0", "");
    a.ok(&["add", "a.lib"]);
    let lock = a.read("forma.lock");
    let manifest = a.read("resources/a.lib/package.toml");
    a.write(
        ".forma/active/targets",
        "forma.lock\nresources/a.lib\nresources/new.lib",
    );
    a.write(".forma/active/old/forma.lock", &lock);
    a.write(".forma/active/old/resources/a.lib/package.toml", &manifest);
    a.write(".forma/active/absent/resources/new.lib", "");
    fs::create_dir_all(a.root().join(".forma/active/new/resources")).unwrap();
    a.write("forma.lock", "broken");
    a.write("resources/a.lib/package.toml", "broken");
    a.write("resources/new.lib/package.toml", "uncommitted");
    a.ok(&["install", "--frozen"]);
    assert_eq!(lock, a.read("forma.lock"));
    assert_eq!(manifest, a.read("resources/a.lib/package.toml"));
    assert!(!a.root().join("resources/new.lib").exists());
}

#[test]
fn missing_path_never_falls_back_and_can_be_removed() {
    let a = App::new();
    a.ok(&["new", "car", "--namespace", "x"]);
    a.ok(&["add", "./car"]);
    fs::rename(a.root().join("car"), a.root().join("moved")).unwrap();
    a.pkg("x.car", "1.0.0", "");
    a.fail(&["install"]);
    a.ok(&["remove", "x.car"]);
    assert!(!a.read("experience.toml").contains("x.car"));
}

#[test]
fn altered_pin_and_ambiguous_candidates() {
    let a = App::new();
    a.pkg("a.lib", "1.0.0", "");
    a.ok(&["add", "a.lib"]);
    a.pkg("a.lib", "1.1.0", "");
    a.write("packages/a.lib-1.0.0/README.md", "changed");
    assert!(a.fail(&["install"]).contains("checksum mismatch"));
    a.pkg("a.lib", "1.1.0+other", "");
    assert!(a.fail(&["install"]).contains("ambiguous"));
}

#[cfg(unix)]
#[test]
fn commit_failure_rolls_back_prior_swaps() {
    let a = App::new();
    a.pkg("a.lib", "1.0.0", "");
    a.pkg("b.lib", "1.0.0", "\"a.lib\"='*'");
    a.ok(&["install"]);
    let lock = a.read("forma.lock");
    let exp = a.read("experience.toml");
    fs::create_dir(a.root().join("resources")).unwrap();
    std::os::unix::fs::symlink("absent", a.root().join("resources/b.lib")).unwrap();
    assert!(a.fail(&["add", "b.lib"]).contains("dangling link"));
    assert_eq!(lock, a.read("forma.lock"));
    assert_eq!(exp, a.read("experience.toml"));
    assert!(!a.root().join("resources/a.lib").exists());
    assert!(a.root().join("resources/b.lib").is_symlink());
    assert!(!a.root().join(".forma/active").exists());
}

#[test]
fn archive_install_and_failed_replacement() {
    let a = App::new();
    a.ok(&["new", "inventory", "--namespace", "x"]);
    a.write("inventory/client/main.lua", "error('do not execute')");
    a.ok(&["build", "inventory"]);
    let archive = "inventory/dist/x.inventory-1.0.0.forma";
    a.ok(&["add", archive]);
    let lock = a.read("forma.lock");
    a.write("inventory/client/main.lua", "changed");
    a.ok(&["build", "inventory"]);
    assert!(a.fail(&["add", archive]).contains("checksum"));
    assert_eq!(lock, a.read("forma.lock"));
    assert_eq!(
        a.read("resources/x.inventory/client/main.lua"),
        "error('do not execute')"
    );
}

#[test]
fn exclusive_writer() {
    let a = App::new();
    a.ok(&["install"]);
    let guard = fs::File::open(a.root().join(".forma/install.guard")).unwrap();
    guard.lock().unwrap();
    assert!(a.fail(&["install"]).contains("another Forma"));
    guard.unlock().unwrap();
    a.ok(&["install", "--locked"]);
}

#[test]
fn exact_versions_latest_and_source_shadowing() {
    let a = App::new();
    a.pkg("team.lib", "1.0.0", "");
    a.pkg("team.lib", "1.2.0", "");
    a.pkg("team.lib", "2.0.0-alpha.1", "");
    a.write(
        "team.lib/package.toml",
        a.read("packages/team.lib-1.0.0/package.toml")
            .replace("team.lib", "wrong.lib"),
    );
    a.ok(&["add", "team.lib@1.0.0"]);
    assert!(a.read("forma.lock").contains("1.0.0"));
    a.ok(&["add", "team.lib"]);
    assert!(!a.read("forma.lock").contains("wrong.lib"));
    a.ok(&["add", "team.lib@latest"]);
    assert!(a.read("forma.lock").contains("1.2.0"));
    a.fail(&["add", "team.lib@1.2.0+other"]);
}

#[test]
fn forma_manifest_and_ambiguous_roots() {
    let a = App::new();
    fs::rename(
        a.root().join("experience.toml"),
        a.root().join("forma.toml"),
    )
    .unwrap();
    a.fail(&["init"]);
    a.pkg("team.lib", "1.0.0", "");
    a.ok(&["add", "team.lib"]);
    assert!(a.read("forma.toml").contains("team.lib"));
    a.write("experience.toml", "schema=1");
    assert!(a.fail(&["install"]).contains("ambiguous"));
}

#[test]
fn version_preserves_comments_and_rejects_invalid_changes() {
    let a = App::new();
    a.write("package.toml","schema=1\n[package]\nid='team.lib'\nname='Example'\ntype='resource'\nversion = '1.2.3' # keep\n");
    assert_eq!(a.ok(&["version"]).trim(), "1.2.3");
    for (change, expected) in [
        ("patch", "1.2.4"),
        ("minor", "1.3.0"),
        ("major", "2.0.0"),
        ("3.0.0-rc.1", "3.0.0-rc.1"),
    ] {
        a.ok(&["version", change]);
        assert_eq!(a.ok(&["version"]).trim(), expected);
        assert!(a.read("package.toml").contains("# keep"));
    }
    let before = a.read("package.toml");
    a.fail(&["version", "3.0"]);
    assert_eq!(a.read("package.toml"), before);
}

#[cfg(unix)]
#[test]
fn recovery_refuses_redirected_backups_before_any_swap() {
    let a = App::new();
    a.write("forma.lock", "preserved");
    a.write(".forma/active/targets", "forma.lock");
    for part in ["new", "absent"] {
        fs::create_dir(a.root().join(".forma/active").join(part)).unwrap();
    }
    a.write("other/forma.lock", "also preserved");
    std::os::unix::fs::symlink(a.root().join("other"), a.root().join(".forma/active/old")).unwrap();
    a.fail(&["install"]);
    assert_eq!(a.read("forma.lock"), "preserved");
    assert_eq!(a.read("other/forma.lock"), "also preserved");
}

#[test]
fn orphaned_lock_pins_cannot_authorize_pruning() {
    let a = App::new();
    a.pkg("team.lib", "1.0.0", "");
    a.ok(&["add", "team.lib"]);
    let mut lock = a
        .read("forma.lock")
        .parse::<toml_edit::DocumentMut>()
        .unwrap();
    lock["roots"]
        .as_table_like_mut()
        .unwrap()
        .remove("team.lib");
    a.write("forma.lock", lock.to_string());
    a.write("experience.toml", "schema=1");
    assert!(a.fail(&["install"]).contains("unreachable"));
    assert!(a.root().join("resources/team.lib/package.toml").exists());
}

#[test]
fn blank_id_request_uses_official_metadata_only_when_no_local_source_exists() {
    let a = App::new();
    let attempt = || {
        Command::new(env!("CARGO_BIN_EXE_forma"))
            .current_dir(a.root())
            .env("FORMA_CACHE_DIR", a.root().join("empty-cache"))
            .args(["add", "team.unknown", "--offline"])
            .output()
            .unwrap()
    };
    let first = attempt();
    assert!(!first.status.success());
    assert!(String::from_utf8_lossy(&first.stderr).contains("offline metadata unavailable"));
    assert!(!a.read("experience.toml").contains("registry"));
    fs::create_dir(a.root().join("packages")).unwrap();
    let local = attempt();
    assert!(!local.status.success());
    assert!(!String::from_utf8_lossy(&local.stderr).contains("offline metadata"));
}

#[test]
fn explicit_build_selects_only_the_matching_local_artifact() {
    let a = App::new();
    a.pkg("team.lib", "1.0.0+a", "");
    a.pkg("team.lib", "1.0.0+b", "");
    a.ok(&["add", "team.lib@1.0.0+b"]);
    a.ok(&["install", "--frozen"]);
    assert!(a.read("forma.lock").contains("1.0.0+b"));
    assert!(a.fail(&["add", "team.lib@^1"]).contains("ambiguous"));
}

#[test]
fn package_origin_is_portable_and_frozen_legacy_bytes_survive() {
    let a = App::new();
    a.pkg("demo.echo", "1.0.0", "");
    fs::rename(
        a.root().join("packages/demo.echo-1.0.0"),
        a.root().join("packages/echo ë"),
    )
    .unwrap();
    a.ok(&["add", "././packages/echo ë"]);
    let snapshot = || [a.read("experience.toml"), a.read("forma.lock")];
    let canonical = snapshot();
    for v in &canonical {
        assert!(v.contains("\"packages/echo ë\""));
    }
    a.ok(&["add", "packages/echo ë"]);
    #[cfg(windows)]
    a.ok(&["add", r".\packages\echo ë"]);
    assert_eq!(snapshot(), canonical);
    a.fail(&["add", "./packages/../packages/echo ë"]);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("echo ë", a.root().join("packages/linked")).unwrap();
        a.fail(&["add", "./packages/linked"]);
        fs::remove_file(a.root().join("packages/linked")).unwrap();
    }
    assert_eq!(snapshot(), canonical);
    for (file, text) in ["experience.toml", "forma.lock"].into_iter().zip(canonical) {
        a.write(file, text.replace("packages/", "./packages/"));
    }
    let legacy = snapshot();
    a.ok(&["install", "--frozen"]);
    assert_eq!(snapshot(), legacy);
}
