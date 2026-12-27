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
fn sdk_registration_selection_and_manual_editor_config() {
    let l = Lab::new();
    for v in ["0.1.0", "0.1.1"] {
        l.write(&format!("{v}/VERSION"), v);
        l.write(
            &format!("{v}/schemas/api.json"),
            serde_json::json!({"version":v,"lua":"5.4","namespaces":{"Log":[{"name":"Info"}],"Commands":[{"name":"Register"}],"Resources":[{"name":"GetCurrent"}]}}).to_string(),
        );
        l.write(
            &format!("{v}/lua/library/forma.lua"),
            format!("---@meta\n-- {v}"),
        );
        l.run(".", &["sdk", "install", "--path", v], true);
    }
    l.run(".", &["sdk", "use", "0.1.0"], true);
    l.world();
    assert!(l.read("hello/.forma/forma.lua").contains("0.1.0"));
    l.write("hello/client/main.lua", "Forma.Log.Unknown('test')");
    assert!(
        l.run("hello", &["check"], true)
            .contains("unknown Forma.Log.Unknown")
            && l.run("hello", &["check", "--json"], true)
                .contains("unknown Forma API references")
    );
    assert!(
        l.run("hello", &["doctor"], true)
            .contains("declarations match")
    );
    l.run(".", &["sdk", "use", "0.1.1"], true);
    assert!(
        l.run("hello", &["doctor"], true)
            .contains("missing or stale")
    );
    l.write("hello/.luarc.json", "custom");
    l.run("hello", &["sdk", "link"], true);
    assert_eq!(l.read("hello/.luarc.json"), "custom");
    assert!(l.read("hello/.forma/forma.lua").contains("0.1.1"));
    l.run(".", &["sdk", "remove", "0.1.1"], true);
    assert!(l.root().join("0.1.1/VERSION").exists());
    l.run(".", &["sdk", "info"], false);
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
        .arg("dev")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let result = {
        sleep(Duration::from_millis(500));
        l.write("hello/client/main.lua", "-- refreshed");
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
