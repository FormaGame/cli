#[path = "support/inventory.rs"]
mod inventory;
#[path = "support/registry.rs"]
mod registry;
use forma::archive::Project;
use std::{fs, process::Command};
use tempfile::{TempDir, tempdir};

const OWNER: &str = "12345678";
const MAINTAINER: &str = "87654321";

const CLAIM: &str = r#"schema = 1
[namespace]
id = "studio"
display_name = "Test studio"
status = "active"

[owner]
provider = "github"
account_id = "42"
username = "example-studio"
"#;
const RECORD: &str = "candidate/packages/test/inventory.toml";
const SOURCE: &str = "source/dist/test.inventory-1.0.0.forma";
const SPORTS: &str = "test.vehicles.sports";
const VERSION: &str = "test.vehicles.sports@1.0.0";

struct Lab {
    dir: TempDir,
    record: String,
}
impl Lab {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        for folder in ["base", "candidate"] {
            registry::seed(&dir.path().join(folder));
        }
        let record = inventory::build(&dir.path().join("source"));
        let lab = Self { dir, record };
        lab.ok(&[
            "governance",
            "init",
            "base",
            "--reviewer",
            "90",
            "--reviewer",
            OWNER,
            "--reviewer",
            "42",
            "--artifacts",
            "source/dist",
        ]);
        lab
    }
    fn run(&self, args: &[&str], ok: bool) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_forma"))
            .current_dir(self.dir.path())
            .args(args)
            .args(["--sandbox", "lab", "--offline"])
            .output()
            .unwrap();
        let msg = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.success(), ok, "{args:?} {msg}");
        assert!(!msg.contains("panicked"), "{msg}");
        msg
    }
    fn ok(&self, args: &[&str]) -> String {
        self.run(args, true)
    }
    fn fail(&self, args: &[&str]) -> String {
        self.run(args, false)
    }
    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.dir.path().join(name), bytes).unwrap();
    }
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.dir.path().join(name)).unwrap()
    }
    fn approve(&self, n: &str) {
        self.ok(&["governance", "approve", n, "--actor", "90"]);
    }
    fn export(&self, path: &str) {
        self.ok(&["governance", "export", path]);
    }
    fn submit(&self, id: &str) {
        self.ok(&["governance", "submit", "candidate", "--actor", id]);
    }
}
#[test]
fn validation_is_not_approval_and_approval_rechecks_bytes() {
    let l = Lab::new();
    l.write(RECORD, &l.record);
    l.ok(&["governance", "validate", "candidate", "--actor", OWNER]);
    assert!(l.ok(&["governance", "list"]).is_empty());
    l.submit(OWNER);
    l.fail(&["governance", "submit", "candidate", "--actor", OWNER]);
    l.fail(&["governance", "approve", "1", "--actor", OWNER]);
    l.fail(&["governance", "approve", "1", "--actor", "99"]);
    l.export("pending");
    assert!(
        !l.dir
            .path()
            .join("pending/packages/test/inventory.toml")
            .exists()
    );
    let original = fs::read(l.dir.path().join(SOURCE)).unwrap();
    l.write(SOURCE, "broken");
    assert!(
        l.fail(&["governance", "approve", "1", "--actor", "90"])
            .contains("checksum")
    );
    l.write(SOURCE, original);
    l.approve("1");
    l.export("approved");
    assert_eq!(l.read("approved/packages/test/inventory.toml"), l.record);
    assert!(l.read("approved/search.toml").contains("test.inventory"));
    l.fail(&["governance", "approve", "1", "--actor", "90"]);
    l.fail(&["governance", "export", "base"]);
    assert!(
        !l.dir
            .path()
            .join("base/packages/test/inventory.toml")
            .exists()
    );
}

#[test]
fn blocks_malformed_records_unrelated_edits_and_spoofed_actors() {
    let l = Lab::new();
    let args = ["governance", "validate", "candidate", "--actor", OWNER];
    for invalid in [
        l.record.replace("github:12345678", "github:999"),
        l.record.replace("github.com", "unrelated.example"),
        l.record.replace("inventory.read", "inventory.write"),
        l.record.replace("test.inventory", "test.other"),
        l.record.replace("size = ", "size = 1"),
        l.record.replace("schema = 1", "schema = 9"),
        format!("{}\"evil.lib\" = \"*\"", l.record),
        l.record.replace("yanked = false", "yanked = true"),
    ] {
        l.write(RECORD, invalid);
        l.fail(&args);
    }
    l.write(RECORD, &l.record);
    l.fail(&["governance", "submit", "candidate", "--actor", "13579"]);
    l.write("candidate/namespaces/test.toml", CLAIM);
    assert!(l.fail(&args).contains("exactly one"));
    l.write("candidate/registry.toml", "schema=99");
    l.fail(&args);
}

#[test]
fn claims_reserved_names_and_separate_ownership_review() {
    let l = Lab::new();
    let submit = ["governance", "submit", "candidate", "--actor", "42"];
    l.write(
        "candidate/namespaces/forma.toml",
        CLAIM.replace("studio", "forma"),
    );
    assert!(l.fail(&submit).contains("reserved"));
    fs::rename(
        l.dir.path().join("candidate/namespaces/forma.toml"),
        l.dir.path().join("candidate/namespaces/studio.toml"),
    )
    .unwrap();
    l.write("candidate/namespaces/studio.toml", CLAIM);
    l.fail(&["governance", "validate", "candidate", "--actor", "999"]);
    l.submit("42");
    l.approve("1");
    l.export("approved");
    assert!(l.read("approved/namespaces.toml").contains("studio"));
    l.write("approved/namespaces/studio.toml", CLAIM.replace("42", "90"));
    assert!(
        l.fail(&["governance", "submit", "approved", "--actor", "42"])
            .contains("separate")
    );
}

#[test]
fn withdrawal_only_changes_flag_and_rebuilds_latest() {
    let l = Lab::new();
    l.fail(&["yank", VERSION, "--actor", MAINTAINER]);
    l.fail(&["yank", VERSION, "--actor", "13579"]);
    l.ok(&["yank", VERSION, "--actor", OWNER]);
    l.approve("1");
    l.export("withdrawn");
    let path = "packages/test/vehicles/sports.toml";
    let original = l.read(&format!("base/{path}"));
    assert_eq!(
        l.read(&format!("withdrawn/{path}")),
        original.replace("yanked = false", "yanked = true")
    );
    assert!(!l.read("withdrawn/search.toml").contains("latest"));
    l.fail(&["yank", VERSION, "--actor", OWNER]);
    l.ok(&["unyank", VERSION, "--actor", OWNER]);
    l.approve("2");
    l.export("restored");
    assert_eq!(l.read(&format!("restored/{path}")), original);
    assert!(l.read("restored/search.toml").contains("1.0.0"));
}

#[test]
fn rejected_and_stale_changes_cannot_be_applied() {
    let l = Lab::new();
    l.ok(&["deprecate", SPORTS, "--actor", OWNER]);
    l.ok(&[
        "governance",
        "reject",
        "1",
        "--actor",
        "90",
        "--reason",
        "Needs migration notes",
    ]);
    assert!(
        l.ok(&["governance", "show", "1"])
            .contains("Needs migration notes")
    );
    l.fail(&["governance", "approve", "1", "--actor", "90"]);
    l.ok(&["deprecate", SPORTS, "--actor", OWNER]);
    l.ok(&["yank", VERSION, "--actor", OWNER]);
    l.approve("2");
    assert!(
        l.fail(&["governance", "approve", "3", "--actor", "90"])
            .contains("stale")
    );
    l.export("result");
    assert!(l.read("result/search.toml").contains("deprecated"));
}

#[test]
fn invitation_removal_and_revoked_publisher() {
    let l = Lab::new();
    l.fail(&["namespace", "invite", "test", "42", "--actor", MAINTAINER]);
    l.ok(&[
        "namespace",
        "invite",
        "test",
        "42",
        "--role",
        "maintainer",
        "--actor",
        OWNER,
    ]);
    l.fail(&["governance", "approve", "1", "--actor", "90"]);
    l.fail(&["governance", "accept", "1", "--actor", "99"]);
    l.ok(&["governance", "accept", "1", "--actor", "42"]);
    l.fail(&["governance", "approve", "1", "--actor", "42"]);
    l.approve("1");
    l.export("current");
    l.write(
        "current/packages/test/inventory.toml",
        l.record.replace("github:12345678", "github:42"),
    );
    l.ok(&["governance", "submit", "current", "--actor", "42"]);
    l.ok(&["namespace", "remove", "test", "42", "--actor", OWNER]);
    l.fail(&["governance", "approve", "3", "--actor", "42"]);
    l.approve("3");
    assert!(
        l.fail(&["governance", "approve", "2", "--actor", "90"])
            .contains("permission")
    );
}

#[test]
fn transfer_requires_consent_and_removes_old_owner() {
    let l = Lab::new();
    l.fail(&["namespace", "transfer", "test", "42", "--actor", MAINTAINER]);
    l.fail(&["namespace", "remove", "test", OWNER, "--actor", OWNER]);
    l.ok(&[
        "namespace",
        "transfer",
        "test",
        MAINTAINER,
        "--actor",
        OWNER,
    ]);
    l.fail(&["governance", "approve", "1", "--actor", "90"]);
    l.ok(&["governance", "accept", "1", "--actor", MAINTAINER]);
    l.approve("1");
    l.fail(&["yank", VERSION, "--actor", OWNER]);
    l.ok(&["yank", VERSION, "--actor", MAINTAINER]);
    l.export("transferred");
    let record = l.read("transferred/namespaces/test.toml");
    assert!(!record.contains(OWNER));
    assert_eq!(record.matches(MAINTAINER).count(), 1);
}

#[cfg(unix)]
#[test]
fn rejects_snapshot_symlinks() {
    let l = Lab::new();
    std::os::unix::fs::symlink(
        "../base/registry.toml",
        l.dir.path().join("candidate/extra.toml"),
    )
    .unwrap();
    l.fail(&["governance", "submit", "candidate", "--actor", OWNER]);
}

fn rebuild(l: &Lab, version: &str, deps: &str) -> String {
    let manifest = l.read("source/package.toml").replace("1.0.0", version);
    let manifest = format!("{manifest}\n[dependencies]\n{deps}\n");
    l.write("source/package.toml", &manifest);
    let src = l.dir.path().join("source");
    Project::load(&src).unwrap().build(&src).unwrap();
    inventory::record(&src, &manifest, version)
}

#[test]
fn rejects_unresolved_dependency_even_when_archive_matches() {
    let l = Lab::new();
    l.write(RECORD, rebuild(&l, "1.0.0", r#""missing.lib" = "^1.0""#));
    assert!(
        l.fail(&["governance", "validate", "candidate", "--actor", OWNER])
            .contains("unresolvable")
    );
}

#[test]
fn next_release_cannot_change_history_or_undo_withdrawal() {
    let l = Lab::new();
    l.write(RECORD, &l.record);
    l.submit(OWNER);
    l.approve("1");
    l.ok(&["yank", "test.inventory@1.0.0", "--actor", OWNER]);
    l.approve("2");
    l.export("next");
    let path = "next/packages/test/inventory.toml";
    let second = rebuild(&l, "1.1.0", "");
    let valid = format!(
        "{}\n{}",
        l.read(path),
        &second[second.find("[versions.").unwrap()..]
    );
    let args = ["governance", "submit", "next", "--actor", OWNER];
    for invalid in [
        valid.replace(
            toml::from_str::<toml::Value>(&l.record).unwrap()["versions"]["1.0.0"]["sha256"]
                .as_str()
                .unwrap(),
            &"a".repeat(64),
        ),
        valid.replace("yanked = true", "yanked = false"),
    ] {
        l.write(path, invalid);
        assert!(l.fail(&args).contains("history"));
    }
    l.write(path, valid);
    l.ok(&args);
    l.approve("3");
    l.ok(&[
        "deprecate",
        SPORTS,
        "--replacement",
        "test.inventory",
        "--actor",
        OWNER,
    ]);
    l.approve("4");
    l.export("end");
    assert!(
        l.read("end/packages/test/vehicles/sports.toml")
            .contains("replacement = \"test.inventory\"")
    );
}

#[test]
fn trusted_import_requires_namespace_records() {
    let l = Lab::new();
    fs::rename(
        l.dir.path().join("base/namespaces/test.toml"),
        l.dir.path().join("owner.toml"),
    )
    .unwrap();
    assert!(
        l.fail(&["governance", "init", "base", "--reviewer", "90"])
            .contains("lacks trusted namespace")
    );
}
