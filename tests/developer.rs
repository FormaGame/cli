use serde_json::Value;
use std::{fs, path::Path, process::Command};
use tempfile::{TempDir, tempdir};
struct Lab(TempDir);
impl Lab {
    fn new() -> Self {
        Self(tempdir().unwrap())
    }
    fn root(&self) -> &Path {
        self.0.path()
    }
    fn write(&self, file: &str, s: impl AsRef<[u8]>) {
        let path = self.root().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, s).unwrap()
    }
    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.root().join(file)).unwrap()
    }
    fn cmd(&self, dir: &str) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_forma"));
        c.current_dir(self.root().join(dir))
            .env("FORMA_DATA_DIR", self.root().join("data"))
            .env_remove("FORMA_CLIENT");
        c
    }
    fn run(&self, dir: &str, args: &[&str], ok: bool) -> String {
        let o = self.cmd(dir).args(args).output().unwrap();
        let msg = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        assert_eq!(o.status.success(), ok, "{args:?} {msg}");
        assert!(!msg.contains("panicked"));
        msg
    }
    fn world(&self) {
        self.run(
            ".",
            &[
                "new",
                "hello",
                "--namespace",
                "test",
                "--template",
                "command",
            ],
            true,
        );
        self.run(".", &["new", "world", "--template", "experience"], true);
        self.run("world", &["add", "../hello"], true);
    }
}
#[test]
fn template_archives_and_conflicts() {
    let l = Lab::new();
    for t in ["bundle", "resource", "command", "lifecycle"] {
        l.run(
            ".",
            &["new", t, "--namespace", "test", "--template", t],
            true,
        );
        l.run(t, &["validate"], true);
        let hash = l.run(t, &["build"], true);
        assert_eq!(hash, l.run(t, &["build"], true));
        let contents = l.run(t, &["inspect", &format!("dist/test.{t}-1.0.0.forma")], true);
        assert!(
            !contents.contains(".luarc")
                && !contents.contains("server/")
                && !contents.contains(".forma/")
        );
        l.run(".", &["new", t, "--namespace", "test"], false);
    }
    l.run(
        ".",
        &[
            "new",
            "a",
            "--namespace",
            "test",
            "--template",
            "command",
            "--type",
            "bundle",
        ],
        false,
    );
    l.run(
        ".",
        &["new", "b", "--namespace", "test", "--kind", "bundle"],
        true,
    );
}
#[test]
fn legacy_registration_and_project_are_preserved() {
    let l = Lab::new();
    l.write("legacy/VERSION", "0.1.0");
    l.write(
        "data/sdks.json",
        r#"{"selected":"0.1.0","installations":{}}"#,
    );
    let before = l.read("data/sdks.json");
    assert!(
        l.run(".", &["sdk", "install", "--path", "legacy"], false)
            .contains("Migrate")
    );
    assert_eq!(l.read("data/sdks.json"), before);
    assert_eq!(l.read("legacy/VERSION"), "0.1.0");
}
#[test]
fn json_reports_installation_damage_without_secrets() {
    let l = Lab::new();
    l.world();
    for cmd in ["check", "doctor"] {
        let data: Value = serde_json::from_str(&l.run("world", &[cmd, "--json"], true)).unwrap();
        assert_eq!(data["schema"], 1);
        assert_eq!(data["ok"], true);
    }
    l.write("world/resources/test.hello/client/main.lua", "modified");
    let data: Value = serde_json::from_str(&l.run("world", &["check", "--json"], false)).unwrap();
    assert_eq!(data["ok"], false);
    l.write(
        "world/experience.toml",
        "schema=1\nregistry='https://secret@invalid'",
    );
    assert!(
        !l.run("world", &["doctor", "--json"], false)
            .contains("secret")
    );
}
#[test]
fn malformed_tables_scripts_and_urls() {
    let l = Lab::new();
    l.world();
    let base = l.read("hello/package.toml");
    let list_scripts = "schema=1\nscripts=[[],[],[]]\n[package]\nname='X'\ntype='resource'\nid='a.b'\nversion='1.0.0'";
    for text in [
        base.replace(
            "shared = [\"shared/config.lua\"]",
            "shared = [\"client/main.lua\"]",
        ),
        base.replace("schema = 1", "schema = 2"),
        base.split("[files]")
            .next()
            .unwrap()
            .replace("schema = 1", "schema = 1\nfiles = [[],[]]"),
        base.replace("schema = 1", "schema = 1\nartifact_role = 'bad'"),
        base.replace("type =", "homepage='https:///host'\ntype ="),
        list_scripts.into(),
    ] {
        l.write("hello/package.toml", text);
        l.run("hello", &["validate"], false);
    }
    for url in [
        "https:///example.org",
        "https:example.org",
        "https://@example.org",
    ] {
        l.run(".", &["init", "--registry", url], false);
    }
    l.write(
        "world/experience.toml",
        "schema=1\n[sources]\n'a.b'='https:/wrong'",
    );
    l.run("world", &["registry", "list"], false);
}
#[test]
fn bounded_manifests_and_locks() {
    let l = Lab::new();
    l.world();
    for (name, size, at, command) in [
        ("hello/package.toml", 256 * 1024, "hello", "validate"),
        ("world/forma.lock", 16 * 1024 * 1024, "world", "tree"),
        ("world/experience.toml", 2 * 1024 * 1024, "world", "check"),
    ] {
        let file = l.root().join(name);
        fs::OpenOptions::new()
            .write(true)
            .open(file)
            .unwrap()
            .set_len(size + 1)
            .unwrap();
        let msg = l.run(at, &[command], false);
        assert!(msg.contains("KiB") || msg.contains("MiB"), "{msg}");
    }
}
#[test]
fn exact_build_lock_and_ordinary_ranges() {
    let l = Lab::new();
    l.world();
    l.run("hello", &["version", "1.0.1+abc"], true);
    l.run("world", &["add", "../hello"], true);
    let text = l.read("world/forma.lock");
    l.write("world/forma.lock", text.replace("=1.0.1+abc", "=1.0.1+xyz"));
    l.run("world", &["tree"], false);
    l.write("world/forma.lock", text.replace("=1.0.1+abc", "^1.0.1+xyz"));
    l.run("world", &["tree"], true);
}
#[test]
fn repair_preserves_edits_and_restores_missing_files() {
    let l = Lab::new();
    l.world();
    let file = "world/resources/test.hello/client/main.lua";
    l.write(file, "custom edit");
    l.run("world", &["install"], false);
    l.run("world", &["repair", "--dry-run"], true);
    assert_eq!(l.read(file), "custom edit");
    let result = l.run("world", &["repair"], true);
    let backup = result
        .lines()
        .find_map(|s| s.strip_prefix("Repair backup retained at "))
        .unwrap();
    assert_eq!(
        l.read(&format!("{backup}/resources/test.hello/client/main.lua")),
        "custom edit"
    );
    assert_eq!(l.read(file), l.read("hello/client/main.lua"));
    fs::remove_file(l.root().join(file)).unwrap();
    l.run("world", &["repair"], true);
    l.run("world", &["check"], true);
    fs::remove_file(l.root().join("world/forma.lock")).unwrap();
    l.run("world", &["repair"], false);
}
#[test]
fn interrupted_repair_restores_edits_and_keeps_invalid_journal() {
    let l = Lab::new();
    l.world();
    let a = l.root().join("world/.forma/active");
    fs::create_dir(&a).unwrap();
    l.run("world", &["tree"], true);
    for sub in ["old", "new", "absent"] {
        fs::create_dir_all(a.join(sub).join("resources")).unwrap();
    }
    l.write("world/.forma/active/targets", "resources/test.hello");
    l.write(
        "world/.forma/active/old/resources/test.hello/edit",
        "recover",
    );
    l.run("world", &["repair", "--dry-run"], false);
    l.run("world", &["tree"], true);
    assert_eq!(l.read("world/resources/test.hello/edit"), "recover");
    l.write("world/.forma/active/unknown", "saved");
    l.run("world", &["repair"], false);
    assert_eq!(l.read("world/.forma/active/unknown"), "saved");
}
#[test]
fn dev_refresh_is_transactional() {
    let l = Lab::new();
    l.world();
    l.write("hello/client/main.lua", "local =");
    let before = l.read("world/forma.lock");
    l.run("world", &["dev", "--once"], false);
    assert_eq!(before, l.read("world/forma.lock"));
    l.write("hello/client/main.lua", "error('never execute this')");
    let report = l.run("hello", &["check", "--json"], true);
    if report.contains("Lua syntax skipped") {
        return;
    }
    l.run("world", &["dev", "--once"], true);
    assert_ne!(before, l.read("world/forma.lock"));
    l.write("world/resources/test.hello/client/main.lua", "local edits");
    l.write("hello/client/main.lua", "-- newer");
    l.run("world", &["dev", "--once"], false);
    assert_eq!(
        l.read("world/resources/test.hello/client/main.lua"),
        "local edits"
    );
}
#[cfg(unix)]
#[test]
fn client_receives_exactly_one_argument() {
    use std::os::unix::fs::PermissionsExt;
    let l = Lab::new();
    l.world();
    fs::rename(l.root().join("world"), l.root().join("My World")).unwrap();
    l.write(
        "Fake Client",
        "#!/bin/sh\n[ \"$#\" = 1 ] || exit 2\nprintf '%s' \"$1\" > received\n",
    );
    let bin = l.root().join("Fake Client");
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    let path = bin.to_str().unwrap();
    l.run(
        ".",
        &[
            "run",
            "--client",
            path,
            "--experience",
            "My World",
            "--dry-run",
        ],
        true,
    );
    assert!(!l.root().join("My World/received").exists());
    l.run("My World", &["run", "--client", path], true);
    assert_eq!(
        l.read("My World/received"),
        format!(
            "-FormaExperience={}",
            l.root().canonicalize().unwrap().join("My World").display()
        )
    );
}

#[test]
fn watcher_refreshes_only_valid_edits() {
    use std::{process::Stdio, thread::sleep, time::Duration};
    let l = Lab::new();
    l.world();
    if l.run("hello", &["check", "--json"], true)
        .contains("Lua syntax skipped")
    {
        return;
    }
    let installed = "world/resources/test.hello/client/main.lua";
    let original = l.read("world/forma.lock");
    let mut process = l
        .cmd("world")
        .args(["dev", "--watch-only"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let result = {
        sleep(Duration::from_millis(500));
        l.write("hello/client/tmp.lua.tmp", "-- refreshed");
        fs::rename(
            l.root().join("hello/client/tmp.lua.tmp"),
            l.root().join("hello/client/main.lua"),
        )
        .unwrap();
        for _ in 0..50 {
            sleep(Duration::from_millis(100));
            if l.read(installed) == "-- refreshed" {
                break;
            }
        }
        let lock = l.read("world/forma.lock");
        l.write("hello/client/main.lua", "local =");
        sleep(Duration::from_millis(1300));
        (
            lock,
            l.read(installed),
            l.read("world/forma.lock"),
            process.try_wait().unwrap(),
        )
    };
    let _ = process.kill();
    let _ = process.wait();
    assert_ne!(result.0, original);
    assert_eq!(result.1, "-- refreshed");
    assert_eq!(result.2, result.0);
    assert!(result.3.is_none());
}

#[test]
fn diagnostics_detect_unmanaged_resources_and_interrupted_empty_world() {
    let l = Lab::new();
    l.world();
    let stray = "world/resources/stray.lib/notes";
    l.write(stray, "retain");
    let before = l.read("world/forma.lock");
    l.write("hello/client/main.lua", "-- edited");
    l.run("world", &["dev", "--once"], false);
    assert_eq!(l.read("world/forma.lock"), before);
    for cmd in ["doctor", "check"] {
        assert!(
            l.run("world", &[cmd, "--json"], false)
                .contains("unmanaged")
        );
    }
    l.write("world/experience.toml", "schema=1");
    fs::remove_file(l.root().join("world/forma.lock")).unwrap();
    l.run("world", &["check"], false);
    assert_eq!(l.read(stray), "retain");
    l.run(".", &["new", "empty", "--template", "experience"], true);
    l.run("empty", &["check"], true);
    l.write("empty/.forma/active/targets", "incomplete");
    l.run("empty", &["doctor"], false);
    assert_eq!(l.read("empty/.forma/active/targets"), "incomplete");
}

#[test]
fn positional_pins_and_unlisted_entries_are_not_tables() {
    let l = Lab::new();
    let digest = "a".repeat(64);
    l.write(
        "forma.lock",
        format!(
            r#"schema=1
roots={{"x.a"="*"}}
package=[["x.a","1.0.0","path","../a","{digest}",[],"resource"]]"#
        ),
    );
    l.run(".", &["tree"], false);
    l.write(
        "experience.toml",
        format!(
            r#"schema=1
[unlisted]
"x.a"=["https://example.org/a.forma","{digest}"]"#
        ),
    );
    l.run(".", &["registry", "list"], false);
}

#[test]
fn json_never_echoes_untrusted_manifest_paths() {
    let l = Lab::new();
    l.world();
    let manifest = l
        .read("hello/package.toml")
        .replace("main.lua", "forma_mock_example.lua");
    l.write("hello/package.toml", manifest);
    for command in ["check", "doctor"] {
        let output = l.run("hello", &[command, "--json"], false);
        assert!(
            output.contains("missing or excluded script") && !output.contains("forma_mock_example")
        );
    }
}

#[test]
fn trusted_client_registration_lifecycle_and_doctor_remediation() {
    use sha2::{Digest, Sha256};

    let l = Lab::new();
    let (platform, rel_dir, dev_name, ship_name) = if cfg!(target_os = "windows") {
        (
            "windows",
            "Forma/Binaries/Win64",
            "Forma.exe",
            "Forma-Win64-Shipping.exe",
        )
    } else if cfg!(target_os = "macos") {
        ("macos", "Forma/Binaries/Mac", "Forma", "Forma-Mac-Shipping")
    } else {
        (
            "linux",
            "Forma/Binaries/Linux",
            "Forma",
            "Forma-Linux-Shipping",
        )
    };
    let sha_file = |p: &Path| format!("{:x}", Sha256::digest(fs::read(p).unwrap()));
    let sha_bytes = |b: &[u8]| format!("{:x}", Sha256::digest(b));

    let dev_root = l.root().join("Clients/DevInstall");
    let dev_exe = dev_root.join(rel_dir).join(dev_name);
    fs::create_dir_all(dev_exe.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_forma"), &dev_exe).unwrap();
    let dev_hash = sha_file(&dev_exe);

    let ship_root = l.root().join("Clients/ShipInstall");
    let ship_exe = ship_root.join(rel_dir).join(ship_name);
    fs::create_dir_all(ship_exe.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_forma"), &ship_exe).unwrap();
    // Append a trailing byte? No, copy another native binary or same binary; same binary hash is fine with distinct build/path.
    let ship_hash = sha_file(&ship_exe);

    // 1. Unreviewed executable without receipt MUST be rejected (never trust filename alone)
    let msg = l.run(
        ".",
        &["client", "register", dev_root.to_str().unwrap()],
        false,
    );
    assert!(msg.contains("receipt"), "{msg}");

    // 2. Write schema-1 engineering receipt OUTSIDE any experience directory
    let make_receipt = |build: &str, program: &str, hash: &str| {
        serde_json::to_vec_pretty(&serde_json::json!({
            "schema": 1,
            "contract": "1.0.0",
            "fingerprint": "9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5",
            "role": "standalone",
            "platform": platform,
            "build": build,
            "program": program,
            "sha256": hash,
            "ipc": [2],
            "source_commit": "08757854380862f5a2c98fd50dee0f594668a987",
            "engine": "5.8.4-58902052+++UE5+Release-5.8"
        }))
        .unwrap()
    };
    let dev_receipt_bytes = make_receipt("development", dev_name, &dev_hash);
    let dev_receipt_sha = sha_bytes(&dev_receipt_bytes);
    let dev_receipt = l.root().join("receipts/dev-client.json");
    fs::create_dir_all(dev_receipt.parent().unwrap()).unwrap();
    fs::write(&dev_receipt, &dev_receipt_bytes).unwrap();

    // Installed engineering game, no previous CLI registrations.
    let installer = l.root().join("data/framework-1/installer");
    let packaged = installer.join("client").join(rel_dir);
    fs::create_dir_all(&packaged).unwrap();
    fs::copy(&dev_exe, packaged.join(dev_name)).unwrap();
    fs::copy(&dev_receipt, installer.join("client.json")).unwrap();
    let inventory = serde_json::json!({"schema":1,"generation":1,"profiles":{},"components":[{
        "kind":"client","buildId":"installed.game","sha256":dev_hash,"manifestSha256":dev_receipt_sha,
        "channel":"engineering","platform":match platform {"windows"=>"Win64","macos"=>"Mac",_=>"Linux"},
        "architecture":if cfg!(target_arch="aarch64"){"arm64"}else{"x86_64"},
        "framework":"1.0.0","fingerprint":"9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5","management":1}]});
    fs::write(installer.join("inventory.json"), inventory.to_string()).unwrap();
    assert!(
        l.run(".", &["client", "info"], true)
            .contains("installed.game")
    );
    fs::write(installer.join("client.json"), "{}").unwrap();
    l.run(".", &["client", "info"], false);
    fs::remove_dir_all(installer).unwrap();

    // Wrong receipt SHA-256 must fail
    l.run(
        ".",
        &[
            "client",
            "register",
            dev_root.to_str().unwrap(),
            "--receipt",
            dev_receipt.to_str().unwrap(),
            "--receipt-sha256",
            &"0".repeat(64),
        ],
        false,
    );

    // Receipt inside an experience directory must fail
    l.world();
    let exp_receipt = l.root().join("world/dev-client.json");
    fs::write(&exp_receipt, &dev_receipt_bytes).unwrap();
    let msg = l.run(
        ".",
        &[
            "client",
            "register",
            dev_root.to_str().unwrap(),
            "--receipt",
            exp_receipt.to_str().unwrap(),
            "--receipt-sha256",
            &dev_receipt_sha,
        ],
        false,
    );
    assert!(msg.contains("experience"), "{msg}");

    // 3. Register development client by packaged directory with valid receipt + independent sha256
    let reg_out = l.run(
        ".",
        &[
            "client",
            "register",
            dev_root.to_str().unwrap(),
            "--receipt",
            dev_receipt.to_str().unwrap(),
            "--receipt-sha256",
            &dev_receipt_sha,
            "--id",
            "local-dev",
            "--json",
        ],
        true,
    );
    let reg: Value = serde_json::from_str(&reg_out).unwrap();
    assert_eq!(reg["ok"], true);
    assert_eq!(reg["client"]["id"], "local-dev");
    assert_eq!(reg["client"]["ipc"], 2);
    assert_eq!(reg["client"]["diagnostics"], "base");
    assert_eq!(reg["client"]["provenance"], "engineering-receipt");

    // forma doctor now reports client pass
    let doc: Value = serde_json::from_str(&l.run("world", &["doctor", "--json"], true)).unwrap();
    let client_row = doc["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["check"] == "client")
        .unwrap();
    assert_eq!(client_row["status"], "pass");
    assert!(
        client_row["message"]
            .as_str()
            .unwrap()
            .contains("local-dev")
    );
    assert!(client_row["message"].as_str().unwrap().contains("base"));

    // 4. Register second (shipping) client by inner executable -> multiple installations supported
    let ship_receipt_bytes = make_receipt("shipping", ship_name, &ship_hash);
    let ship_receipt_sha = sha_bytes(&ship_receipt_bytes);
    let ship_receipt = l.root().join("receipts/ship-client.json");
    fs::write(&ship_receipt, &ship_receipt_bytes).unwrap();
    l.run(
        ".",
        &[
            "client",
            "register",
            ship_exe.to_str().unwrap(),
            "--receipt",
            ship_receipt.to_str().unwrap(),
            "--receipt-sha256",
            &ship_receipt_sha,
            "--id",
            "local-ship",
        ],
        true,
    );
    let list: Value =
        serde_json::from_str(&l.run(".", &["client", "list", "--json"], true)).unwrap();
    assert_eq!(list["clients"].as_array().unwrap().len(), 2);
    l.run(".", &["client", "use", "local-ship"], true);
    let info: Value =
        serde_json::from_str(&l.run(".", &["client", "info", "--json"], true)).unwrap();
    assert_eq!(info["client"]["id"], "local-ship");
    assert_eq!(info["client"]["build"], "shipping");

    // 5. Simulate changed binary checksum on local-ship -> doctor & info detect and give remediation
    let mut modified = fs::read(&ship_exe).unwrap();
    modified.push(0);
    fs::write(&ship_exe, &modified).unwrap();
    let doc_bad: Value =
        serde_json::from_str(&l.run("world", &["doctor", "--json"], true)).unwrap();
    let row_bad = doc_bad["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["check"] == "client")
        .unwrap();
    assert_eq!(row_bad["status"], "warning");
    assert!(row_bad["message"].as_str().unwrap().contains("checksum"));
    assert!(
        row_bad["message"]
            .as_str()
            .unwrap()
            .contains("forma client register")
    );
    let info_bad = l.run(".", &["client", "info", "local-ship"], false);
    assert!(info_bad.contains("checksum_mismatch"), "{info_bad}");

    // 6. Simulate moved installation on local-dev -> switch to local-dev and verify doctor flags missing
    let moved_root = l.root().join("Clients/DevMoved");
    fs::rename(&dev_root, &moved_root).unwrap();
    l.run(".", &["client", "remove", "local-ship"], true);
    let doc_moved: Value =
        serde_json::from_str(&l.run("world", &["doctor", "--json"], true)).unwrap();
    let row_moved = doc_moved["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["check"] == "client")
        .unwrap();
    assert_eq!(row_moved["status"], "warning");
    assert!(
        row_moved["message"]
            .as_str()
            .unwrap()
            .contains("missing or moved")
    );
    assert!(
        row_moved["message"]
            .as_str()
            .unwrap()
            .contains("forma client remove local-dev")
    );

    // 7. Re-register moved installation under the same ID -> cleanly replaces stale entry
    l.run(
        ".",
        &[
            "client",
            "register",
            moved_root.to_str().unwrap(),
            "--receipt",
            dev_receipt.to_str().unwrap(),
            "--receipt-sha256",
            &dev_receipt_sha,
            "--id",
            "local-dev",
        ],
        true,
    );
    let info_ok: Value =
        serde_json::from_str(&l.run(".", &["client", "info", "--json"], true)).unwrap();
    assert_eq!(info_ok["ok"], true);
    assert_eq!(info_ok["client"]["status"], "ok");

    // 8. Remove registration -> doctor reports missing client with register command
    l.run(".", &["client", "remove", "local-dev"], true);
    let doc_empty: Value =
        serde_json::from_str(&l.run("world", &["doctor", "--json"], true)).unwrap();
    let row_empty = doc_empty["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["check"] == "client")
        .unwrap();
    assert_eq!(row_empty["status"], "warning");
    assert!(
        row_empty["message"]
            .as_str()
            .unwrap()
            .contains("forma client register")
    );
}

#[test]
fn creator_actions_for_project_changes() {
    let l = Lab::new();
    assert!(
        l.run(".", &["sdk", "info", "--json"], true)
            .contains("\"missing\"")
    );
    l.world();
    let original = l.read("world/forma.lock");
    let manifest = l.read("hello/package.toml");
    for (edit, note) in [
        (
            manifest.replace("version = \"1.0.0\"", "version = \"1.0.1\""),
            "version changed",
        ),
        (
            format!("{manifest}\n\"test.another\" = \"^1.0.0\"\n"),
            "added dependency",
        ),
        (
            manifest.replace("[\"commands\"]", "[\"commands\", \"log\"]"),
            "new permissions",
        ),
    ] {
        l.write("hello/package.toml", edit);
        let out = l.run("world", &["dev", "--once"], false);
        assert!(
            out.contains(note) && out.contains("test.hello") && out.contains("forma install"),
            "{out}"
        );
        assert_eq!(l.read("world/forma.lock"), original);
    }
    l.write("hello/package.toml", manifest);
    l.run("world", &["dev", "--once"], true);
    l.write("world/.forma/recovered-user/data", "preserve");
    l.run("world", &["clean"], true);
    assert_eq!(l.read("world/.forma/recovered-user/data"), "preserve");
}
