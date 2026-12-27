#[path = "support/api.rs"]
mod api;
#[path = "support/inventory.rs"]
mod inventory;
#[path = "support/registry.rs"]
mod registry;
use forma::archive::Project;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
    thread,
};
use tempfile::{TempDir, tempdir};

struct Fixture {
    root: TempDir,
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    server: Option<thread::JoinHandle<()>>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = TcpStream::connect(self.base.trim_start_matches("http://"));
        self.server.take().unwrap().join().unwrap();
    }
}
impl Fixture {
    fn new() -> Self {
        let root = tempdir().unwrap();
        let site = root.path().join("site");
        fs::create_dir_all(site.join("packages/team")).unwrap();
        registry::seed(&site);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let server = thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let path = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .trim_start_matches('/')
                    .to_owned();
                for header in reader.lines() {
                    if header.unwrap().is_empty() {
                        break;
                    }
                }
                log.lock().unwrap().push(path.clone());
                let (status, data) = match fs::read(site.join(path.split('?').next().unwrap())) {
                    Ok(bytes) if bytes.starts_with(b"REDIRECT ") => (
                        format!(
                            "302 Found\r\nLocation: {}",
                            String::from_utf8_lossy(&bytes[9..])
                        ),
                        vec![],
                    ),
                    Ok(bytes) => ("200 OK".into(), bytes),
                    Err(_) => ("404 Not Found".into(), vec![]),
                };
                let _ = write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                let _ = socket.write_all(&data);
            }
        });
        let f = Self {
            root,
            base,
            requests,
            server: Some(server),
        };
        f.ok(&["init"]);
        f
    }
    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }
    fn run(&self, args: &[&str], ok: bool) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_forma"))
            .current_dir(self.root.path())
            .env("FORMA_CACHE_DIR", self.path("cache"))
            .env("FORMA_CACHE_MAX_BYTES", "1048576")
            .args(args)
            .output()
            .unwrap();
        let msg = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.success(), ok, "{args:?} {msg}");
        assert!(!msg.contains("panicked"), "{msg}");
        msg
    }
    fn ok(&self, args: &[&str]) -> String {
        self.run(args, true)
    }
    fn fail(&self, args: &[&str]) -> String {
        self.run(args, false)
    }
    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }
    fn set(&self, name: &str, contents: impl AsRef<[u8]>) {
        fs::write(self.path(name), contents).unwrap();
    }
    fn release(&self, name: &str, version: &str, deps: &str, yanked: bool) {
        let src = self.path("source");
        fs::create_dir_all(src.join("client")).unwrap();
        let kind = if name == "pack" { "bundle" } else { "resource" };
        self.set(
            "source/client/main.lua",
            format!("error('never run {version}')"),
        );
        let package = format!("id='team.{name}'\nname='{name}'\ntype='{kind}'\n");
        self.set(
            "source/package.toml",
            format!("schema=1\n[package]\n{package}version='{version}'\n[dependencies]\n{deps}\n"),
        );
        Project::load(&src).unwrap().build(&src).unwrap();
        let file = format!("team.{name}-{version}.forma");
        let bytes = fs::read(src.join("dist").join(&file)).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        self.set(&format!("site/{file}"), &bytes);
        let record = format!("site/packages/team/{name}.toml");
        let mut text=fs::read_to_string(self.path(&record)).unwrap_or_else(|_|format!("schema=1\n[package]\n{package}namespace='team'\nstatus='active'\ndescription='Sample'\nrepository='https://example.org'\n"));
        text.push_str(&format!(
            r#"
[versions."{version}"]
url="{}/{file}"
sha256="{hash}"
size={}
manifest_schema=1
yanked={yanked}
publisher="github:1234"
published_at=2026-01-01T00:00:00Z
[versions."{version}".dependencies]
{deps}
"#,
            self.base,
            bytes.len()
        ));
        self.set(&record, text);
    }
}

#[test]
fn bundle_install_cache_and_offline_recovery() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    f.release("pack", "1.0.0", "'team.lib'='^1'", false);
    f.ok(&["add", "team.pack", "--registry", &f.base]);
    assert!(
        f.read("forma.lock")
            .contains(&format!("registry:fixture@{}/", f.base))
    );
    assert!(!f.path("resources/team.pack").exists());
    let log = f.requests.lock().unwrap().clone();
    assert_eq!(log.len(), 5);
    fs::rename(f.path("resources"), f.path("previous")).unwrap();
    f.ok(&["install", "--frozen"]);
    assert!(
        f.read("resources/team.lib/client/main.lua")
            .contains("never run")
    );
    f.ok(&["info", "team.lib", "--offline"]);
    assert_eq!(*f.requests.lock().unwrap(), log);
    f.ok(&["cache", "verify"]);
    assert!(f.ok(&["cache", "list"]).contains(".forma"));
    let cache = f.path("cache/registry-v1");
    let file = fs::read_dir(&cache)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().unwrap() == "forma")
        .unwrap();
    fs::write(file, "changed").unwrap();
    f.fail(&["cache", "verify"]);
    f.fail(&["install", "--frozen"]);
    f.ok(&["install", "--locked"]);
    assert_eq!(
        f.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.ends_with(".forma"))
            .count(),
        3
    );
    fs::write(cache.join("unrelated"), "keep").unwrap();
    f.ok(&["cache", "clean"]);
    assert!(cache.join("unrelated").exists());
    f.fail(&["install", "--offline"]);
    assert!(f.path("resources/team.lib").exists());
}

#[test]
fn compatible_update_and_rollback() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    f.ok(&["add", "team.lib@^1", "--registry", &f.base]);
    let old = f.read("forma.lock");
    f.release("lib", "1.1.0", "", false);
    f.release("lib", "1.2.0", "", true);
    f.release("lib", "2.0.0", "", false);
    f.release("lib", "3.0.0-alpha.1", "", false);
    f.ok(&["install"]);
    assert!(f.ok(&["outdated"]).contains("1.0.0  1.1.0  2.0.0"));
    assert!(f.ok(&["update", "--dry-run"]).contains("1.0.0 -> 1.1.0"));
    assert_eq!(f.read("forma.lock"), old);
    let artifact = "site/team.lib-1.1.0.forma";
    let mut bytes = fs::read(f.path(artifact)).unwrap();
    bytes[20] ^= 1;
    f.set(artifact, &bytes);
    assert!(f.fail(&["update"]).contains("checksum mismatch"));
    assert_eq!(f.read("forma.lock"), old);
    assert!(
        f.read("resources/team.lib/client/main.lua")
            .contains("1.0.0")
    );
    bytes[20] ^= 1;
    f.set(artifact, bytes);
    f.ok(&["update", "team.lib"]);
    assert!(
        f.read("resources/team.lib/client/main.lua")
            .contains("1.1.0")
    );
    f.ok(&["install", "--frozen"]);
}

#[test]
fn discovery_and_status() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    f.release("lib", "2.0.0", "", true);
    let meta = "site/packages/team/lib.toml";
    f.set(
        meta,
        f.read(meta)
            .replace("'active'", "'deprecated'\nreplacement='team.next'"),
    );
    assert!(
        f.ok(&[
            "search",
            "sports",
            "--type",
            "resource",
            "--registry",
            &f.base
        ])
        .contains("test.vehicles.sports")
    );
    assert!(
        f.ok(&["versions", "team.lib", "--registry", &f.base])
            .contains("2.0.0 (yanked)")
    );
    let info = f.ok(&["info", "team.lib@2.0.0", "--registry", &f.base]);
    assert!(info.contains("Recommended replacement: team.next"));
    assert!(info.contains("Latest stable: 1.0.0") && info.contains("deprecated"));
    assert!(
        f.fail(&["info", "team.missing", "--registry", &f.base])
            .contains("404")
    );
    f.set(
        meta,
        f.read(meta)
            .replace("'deprecated'\nreplacement='team.next'", "'suspended'"),
    );
    assert!(
        f.fail(&["add", "team.lib", "--registry", &f.base])
            .contains("suspended")
    );
    assert!(!f.path("forma.lock").exists());
}

#[test]
fn malformed_metadata_and_unavailable_artifacts() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    let meta = "site/packages/team/lib.toml";
    let good = f.read(meta);
    let args = ["add", "team.lib", "--registry", &f.base];
    for bad in [
        good.replace("schema=1", "schema=2"),
        good.replace("team.lib", "team.other"),
        good.replace(&f.base, "http://localhost:1"),
        good.replace("dependencies]", "dependencies]\n'bad.id'='latest'"),
        good.replace("size=", "size=99999"),
    ] {
        f.set(meta, bad);
        f.fail(&args);
    }
    f.set(meta, &good);
    f.set("site/team.lib-1.0.0.forma", "REDIRECT /gone");
    assert!(f.fail(&args).contains("404"));
    f.set(
        "site/team.lib-1.0.0.forma",
        "REDIRECT http://127.0.0.1:1/other",
    );
    assert!(f.fail(&args).contains("untrusted"));
    assert!(!f.read("experience.toml").contains("registry"));
}

#[test]
fn manifest_mismatch_and_locked_origin_change() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    let meta = "site/packages/team/lib.toml";
    let record = f.read(meta);
    f.set(meta, record.replace("'resource'", "'bundle'"));
    let args = ["add", "team.lib", "--registry", &f.base];
    assert!(f.fail(&args).contains("disagrees"));
    f.set(meta, &record);
    f.ok(&args);
    f.set(meta, record.replace(".forma\"", ".other\""));
    assert!(f.fail(&["install"]).contains("origin changed"));
    f.ok(&["install", "--frozen"]);
    f.set(
        "experience.toml",
        f.read("experience.toml")
            .replace(&f.base, "http://127.0.0.1:1"),
    );
    assert!(f.fail(&["install"]).contains("source changed"));
}

#[test]
fn targeted_update_preserves_unrelated_pins_and_reuses_cache() {
    let f = Fixture::new();
    f.release("chat", "1.0.0", "", false);
    f.release("bank", "1.0.0", "", false);
    f.ok(&["add", "team.chat", "--registry", &f.base]);
    f.ok(&["add", "team.bank"]);
    f.release("chat", "1.1.0", "", false);
    f.release("bank", "1.1.0", "", false);
    f.ok(&["update", "team.chat"]);
    let tree = f.ok(&["tree"]);
    assert!(tree.contains("team.chat@1.1.0") && tree.contains("team.bank@1.0.0"));
    f.ok(&["update"]);
    assert!(f.ok(&["tree"]).contains("team.bank@1.1.0"));
    assert_eq!(
        f.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.ends_with(".forma"))
            .count(),
        4
    );
}

#[test]
fn invalid_registry_and_offline_cache_miss_do_not_change_experience() {
    let f = Fixture::new();
    let initial = f.read("experience.toml");
    f.fail(&["add", "team.chat", "--registry", &f.base, "--offline"]);
    f.fail(&[
        "info",
        "team.chat",
        "--registry",
        "https://user:secret@example.org/",
        "--offline",
    ]);
    assert!(f.requests.lock().unwrap().is_empty());
    let file = "site/registry.toml";
    f.set(
        file,
        f.read(file)
            .replace("require_checksum = true", "require_checksum = false"),
    );
    assert!(
        f.fail(&["add", "team.chat", "--registry", &f.base])
            .contains("policy")
    );
    assert_eq!(f.read("experience.toml"), initial);
    assert!(!f.path("forma.lock").exists());
}

#[test]
fn typed_dependency_mismatch_prevents_installation() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    f.release("chat", "1.0.0", "'team.lib'='^1'", false);
    let file = "site/packages/team/chat.toml";
    f.set(file, f.read(file).replace("'^1'", "'=1.0.0'"));
    assert!(
        f.fail(&["add", "team.chat", "--registry", &f.base])
            .contains("disagrees")
    );
    assert!(!f.path("resources/team.chat").exists());
}

#[test]
fn init_registry_and_redirected_release() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    fs::rename(f.path("experience.toml"), f.path("initial")).unwrap();
    f.ok(&["init", "--registry", &f.base]);
    let file = "site/team.lib-1.0.0.forma";
    fs::rename(f.path(file), f.path("site/release")).unwrap();
    f.set(file, "REDIRECT /release?signature=temporary");

    f.ok(&["add", "team.lib"]);
    assert!(!f.read("forma.lock").contains("temporary"));
    assert!(f.read("forma.lock").contains("team.lib-1.0.0.forma"));
}

#[test]
fn namespace_info_does_not_need_login_and_checks_cached_record() {
    let f = Fixture::new();

    let path = "site/namespaces/test.toml";
    f.set(path, registry::identity::RECORD);
    let info = f.ok(&["namespace", "info", "test", "--registry", &f.base]);
    assert!(info.contains("Owner") && info.contains("Maintainer") && info.contains("Contributor"));
    let seen = f.requests.lock().unwrap().len();
    f.ok(&[
        "namespace",
        "members",
        "test",
        "--registry",
        &f.base,
        "--offline",
    ]);
    assert_eq!(seen, f.requests.lock().unwrap().len());
    f.set(path, f.read(path).replace("test", "other"));
    f.fail(&["namespace", "info", "test", "--registry", &f.base]);
}

#[test]
fn invalid_identity_commands_never_contact_a_registry_or_read_keychain() {
    let f = Fixture::new();
    for args in [
        &["namespace", "claim", "forma"][..],
        &["namespace", "claim", "studio"],
        &["namespace", "permissions", "studio..cars"],
        &["auth", "status", "--offline"],
    ] {
        f.fail(&[args, &["--registry", f.base.as_str()]].concat());
    }
    for token in [None, Some("fake-ci-secret")] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_forma"));
        cmd.current_dir(f.root.path())
            .args(["login", "--non-interactive", "--registry", &f.base])
            .env_remove("FORMA_GITHUB_REGISTRY")
            .env_remove("FORMA_GITHUB_TOKEN");
        if let Some(secret) = token {
            cmd.env("FORMA_GITHUB_TOKEN", secret);
        }
        let result = cmd.output().unwrap();
        assert!(!result.status.success());
        let message = String::from_utf8_lossy(&result.stderr);
        assert!(message.contains(if token.is_some() {
            "different registry"
        } else {
            "missing FORMA_GITHUB_TOKEN"
        }));
        assert!(!message.contains("fake-ci-secret"));
    }
    assert!(f.requests.lock().unwrap().is_empty());
}

#[test]
fn governance_rechecks_mock_artifacts_without_following_external_redirects() {
    let f = Fixture::new();
    fs::create_dir_all(f.path("base/namespaces")).unwrap();
    f.set("base/registry.toml", f.read("site/registry.toml"));
    f.set("base/namespaces/test.toml", registry::identity::RECORD);
    f.ok(&[
        "governance",
        "init",
        "base",
        "--sandbox",
        "box",
        "--reviewer",
        "90",
        "--artifacts",
        &f.base,
    ]);
    f.ok(&["governance", "export", "candidate", "--sandbox", "box"]);
    fs::create_dir_all(f.path("candidate/packages/test")).unwrap();
    f.set(
        "candidate/packages/test/inventory.toml",
        inventory::build(&f.path("source")),
    );
    let name = "test.inventory-1.0.0.forma";
    let source = f.path("source");
    let bytes = fs::read(source.join("dist").join(name)).unwrap();
    let path = format!("site/{name}");
    f.set(&path, &bytes);
    let submit = [
        "governance",
        "submit",
        "candidate",
        "--actor",
        "12345678",
        "--sandbox",
        "box",
    ];
    f.fail(&[&submit[..], &["--offline"]].concat());
    assert!(f.requests.lock().unwrap().is_empty());
    f.ok(&submit);
    let approve = [
        "governance",
        "approve",
        "1",
        "--actor",
        "90",
        "--sandbox",
        "box",
    ];
    f.set(&path, "REDIRECT http://127.0.0.1:1/invalid");
    f.fail(&approve);
    f.set(&path, bytes);
    f.ok(&approve);
    assert_eq!(*f.requests.lock().unwrap(), [name; 3]);
}

#[test]
fn withdrawal_exception_requires_policy_and_locked_pin() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    f.ok(&["add", "team.lib", "--registry", &f.base]);
    let meta = "site/packages/team/lib.toml";
    f.set(meta, f.read(meta).replace("yanked=false", "yanked=true"));
    f.fail(&["install", "--locked"]);
    let config = "site/registry.toml";
    f.set(
        config,
        f.read(config)
            .replace("[policy]", "[policy]\nallow_locked_yanked = true"),
    );
    f.ok(&["install", "--locked"]);
    f.ok(&["install", "--frozen"]);
    f.fail(&["install"]);
    f.fail(&["update"]);
    f.set(meta, f.read(meta).replace("'active'", "'suspended'"));
    f.fail(&["install", "--locked"]);
}

#[test]
fn private_api_rejects_redirect_corruption_and_wrong_role_even_with_matching_digest() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    let full = fs::read(f.path("site/team.lib-1.0.0.forma")).unwrap();
    let sha = format!("{:x}", Sha256::digest(&full));
    fs::create_dir_all(f.path("site/v1/packages/team.lib")).unwrap();
    fs::create_dir_all(f.path("site/v1/artifacts/team.lib/1.0.0")).unwrap();
    let meta = "site/v1/packages/team.lib/client";
    let artifact = "site/v1/artifacts/team.lib/1.0.0/client";
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_forma"))
            .current_dir(f.root.path())
            .args([
                "api",
                "install",
                "team.lib",
                "new",
                "--role",
                "client",
                "--registry",
                &f.base,
            ])
            .env("FORMA_API_TOKEN", "forma_mock_alice")
            .env("FORMA_API_ORIGIN", &f.base)
            .output()
            .unwrap();
        assert!(!out.status.success() && !f.path("new").exists());
        String::from_utf8(out.stderr).unwrap()
    };
    f.set(meta, "REDIRECT /leaked");
    assert!(run().contains("redirect"));
    assert_eq!(f.requests.lock().unwrap().len(), 1);
    f.set(meta,serde_json::json!({
        "schema":1,"id":"team.lib","organization":"team","visibility":"private","kind":"resource","role":"client",
        "versions":{"1.0.0":{"size":full.len(),"sha256":sha,"dependencies":{},"yanked":false}}
    }).to_string());
    f.set(artifact, "damaged");
    assert!(run().contains("integrity"));
    f.set(artifact, full);
    assert!(run().contains("role or dependency mismatch"));
    assert!(fs::read_dir(f.root.path()).unwrap().all(|e| {
        !e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".forma-private-")
    }));
}

#[test]
fn private_install_requires_matching_publisher_signature_even_on_locked_replay() {
    let f = Fixture::new();
    for path in [
        "packages/studio.base",
        "artifacts/studio.base/1.0.0",
        "signatures/studio.base/1.0.0",
    ] {
        fs::create_dir_all(f.path(&format!("site/v1/{path}"))).unwrap();
    }
    let root = f.root.path();
    api::build(root);
    api::sign(root);
    let src = f.path("base");
    let bytes = fs::read(src.join("dist/studio.base-1.0.0-client.forma")).unwrap();
    f.set("site/v1/artifacts/studio.base/1.0.0/client", &bytes);
    f.set("site/v1/packages/studio.base/client",serde_json::json!({
        "schema":1,"id":"studio.base","organization":"studio","visibility":"private","kind":"resource","role":"client",
        "versions":{"1.0.0":{"size":bytes.len(),"sha256":format!("{:x}",Sha256::digest(&bytes)),"dependencies":{},"yanked":false}}
    }).to_string());
    let install = |locked: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_forma"));
        cmd.current_dir(f.root.path())
            .args([
                "api",
                "install",
                "studio.base",
                if locked { "copy" } else { "first" },
                "--role",
                "client",
                "--registry",
                &f.base,
            ])
            .env("FORMA_API_TOKEN", "forma_mock_bob")
            .env("FORMA_API_ORIGIN", &f.base)
            .env("FORMA_API_TRUST_DIR", f.path("trust"));
        if locked {
            cmd.args(["--locked", "first/forma.lock"]);
        }
        cmd.output().unwrap()
    };
    let sig = "site/v1/signatures/studio.base/1.0.0/client";
    assert!(!install(false).status.success());
    assert!(!f.path("first").exists());
    f.set(
        sig,
        fs::read(src.join("dist/studio.base-1.0.0-client.forma.sig")).unwrap(),
    );
    let key = f.path("trust/studio.pub");
    let public = fs::read(&key).unwrap();
    fs::rename(&key, f.path("saved.pub")).unwrap();
    assert!(!install(false).status.success());
    fs::write(&key, [0; 32]).unwrap();
    assert!(!install(false).status.success());
    assert!(!f.path("first").exists());
    fs::write(&key, public).unwrap();
    assert!(install(false).status.success());
    f.set(
        sig,
        fs::read(src.join("dist/studio.base-1.0.0-server.forma.sig")).unwrap(),
    );
    let result = install(true);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("signature verification failed"));
    assert!(!f.path("copy").exists());
}

#[test]
fn two_registries_resolve_by_binding_and_never_fall_back() {
    let a = Fixture::new();
    let b = Fixture::new();
    a.release("app", "1.0.0", "'team.lib'='^1'", false);
    a.release("lib", "1.9.0", "", false);
    b.release("lib", "1.0.0", "", false);
    a.ok(&["registry", "add", "studio", &b.base]);
    a.ok(&["registry", "add", "main", &a.base]);
    a.ok(&["registry", "bind", "team", "studio"]);
    a.fail(&["registry", "remove", "studio"]);
    a.ok(&["registry", "bind", "team.app", "main"]);
    a.ok(&["add", "team.app"]);
    let lock = a.read("forma.lock");
    assert!(lock.contains(&a.base) && lock.contains(&b.base) && !lock.contains("1.9.0"));
    a.ok(&["install", "--frozen"]);
    assert!(a.ok(&["versions", "team.lib"]).contains("1.0.0"));
    fs::rename(b.path("site/packages/team/lib.toml"), b.path("gone")).unwrap();
    a.fail(&["update"]);
    a.fail(&["info", "team.lib"]);
    assert_eq!(lock, a.read("forma.lock"));
    assert!(
        !a.requests
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.contains("team/lib.toml"))
    );
}

#[test]
fn registry_pin_cannot_be_replaced_by_a_path() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    f.ok(&["registry", "add", "studio", &f.base]);
    f.ok(&["add", "team.lib", "--registry", "studio"]);
    let lock = f.read("forma.lock");
    f.set("source/client/main.lua", "local edit");
    assert!(f.fail(&["add", "./source"]).contains("source changed"));
    assert_eq!(lock, f.read("forma.lock"));
}

#[test]
fn unlisted_urls_require_a_trusted_digest_and_preserve_the_origin() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    let url = format!("{}/team.lib-1.0.0.forma", f.base);
    let sha = format!(
        "{:x}",
        Sha256::digest(fs::read(f.path("site/team.lib-1.0.0.forma")).unwrap())
    );
    f.fail(&["add", &url]);
    f.fail(&["add", &format!("{url}?token=secret"), "--sha256", &sha]);
    assert!(f.requests.lock().unwrap().is_empty());
    assert!(
        f.fail(&["add", &url, "--sha256", &"0".repeat(64)])
            .contains("checksum")
    );
    assert!(!f.path("forma.lock").exists());
    f.ok(&["add", &url, "--sha256", &sha]);
    let before = f.read("forma.lock");
    assert!(before.contains("unlisted") && before.contains(&url) && before.contains(&sha));
    let log = f.requests.lock().unwrap().clone();
    fs::rename(f.path("resources"), f.path("old")).unwrap();
    f.ok(&["install", "--frozen"]);
    assert!(f.path("resources/team.lib/client/main.lua").exists());
    f.fail(&["add", &format!("{}/other.forma", f.base), "--sha256", &sha]);
    assert_eq!(before, f.read("forma.lock"));
    assert_eq!(log, *f.requests.lock().unwrap());
    let original = f.read("experience.toml");
    f.set(
        "experience.toml",
        original.replace(&url, &format!("{}/different.forma", f.base)),
    );
    for args in [
        &["install"][..],
        &["install", "--frozen"],
        &["outdated"],
        &["update"],
        &["add", "team.lib"],
    ] {
        assert!(f.fail(args).contains("source changed"));
    }
    assert_eq!(log, *f.requests.lock().unwrap());
    f.set("experience.toml", original);
    f.ok(&["remove", "team.lib"]);
    assert!(!f.read("experience.toml").contains(&url));
}

#[test]
fn unlisted_cannot_replace_accepted_registry_release() {
    let f = Fixture::new();
    f.release("lib", "1.0.0", "", false);
    f.ok(&["add", "team.lib", "--registry", &f.base]);
    let before = f.read("forma.lock");
    let url = format!("{}/team.lib-1.0.0.forma", f.base);
    let sha = format!(
        "{:x}",
        Sha256::digest(fs::read(f.path("site/team.lib-1.0.0.forma")).unwrap())
    );
    assert!(
        f.fail(&["add", &url, "--sha256", &sha])
            .contains("source changed")
    );
    assert_eq!(before, f.read("forma.lock"));
}

// Exercise specification §34 across real CLI commands. The trusted candidate
// keeps its GitHub URL. Only the mock consumer's copy points at loopback.
#[test]
fn reviewed_package_reaches_an_experience_and_updates_after_a_patch() {
    let f = Fixture::new();
    fs::create_dir_all(f.path("base/namespaces")).unwrap();
    f.set("base/registry.toml", f.read("site/registry.toml"));
    f.set("base/namespaces/test.toml", registry::identity::RECORD);
    fs::create_dir_all(f.path("site/packages/test")).unwrap();
    let template = inventory::build(&f.path("publisher"));
    f.ok(&["build", "publisher"]);
    f.ok(&[
        "governance",
        "init",
        "base",
        "--sandbox",
        "box",
        "--artifacts",
        "publisher/dist",
        "--reviewer",
        "90",
        "--offline",
    ]);

    for (number, version) in [("1", "1.0.0"), ("2", "1.0.1")] {
        if number == "2" {
            f.ok(&["version", "patch", "--path", "publisher"]);
            f.set("publisher/client/main.lua", "-- new inventory patch");
            f.ok(&["build", "publisher"]);
        }
        let file = format!("test.inventory-{version}.forma");
        let artifact = fs::read(f.path(&format!("publisher/dist/{file}"))).unwrap();
        let digest = format!("{:x}", Sha256::digest(&artifact));
        let preview: serde_json::Value = serde_json::from_str(&f.ok(&[
            "publish",
            "--registry",
            "official",
            "publisher",
            "--dry-run",
            "--json",
            "--offline",
        ]))
        .unwrap();
        assert_eq!(preview["sha256"], digest);
        let candidate = format!("candidate{number}");
        let path = "packages/test/inventory.toml";
        f.ok(&["governance", "export", &candidate, "--sandbox", "box"]);
        let record = format!("{candidate}/{path}");
        fs::create_dir_all(f.path(&format!("{candidate}/packages/test"))).unwrap();
        if number == "1" {
            f.set(&record, &template);
        } else {
            let mut doc = f.read(&record).parse::<toml_edit::DocumentMut>().unwrap();
            let mut next = doc["versions"]["1.0.0"].clone();
            next["sha256"] = toml_edit::value(&digest);
            next["size"] = toml_edit::value(artifact.len() as i64);
            next["url"] = toml_edit::value(next["url"].as_str().unwrap().replace("1.0.0", version));
            doc["versions"][version] = next;
            f.set(&record, doc.to_string());
        }
        f.ok(&[
            "governance",
            "submit",
            &candidate,
            "--sandbox",
            "box",
            "--actor",
            "12345678",
            "--offline",
        ]);
        f.ok(&[
            "governance",
            "approve",
            number,
            "--actor",
            "90",
            "--sandbox",
            "box",
            "--offline",
        ]);
        let export = format!("accepted{number}");
        f.ok(&["governance", "export", &export, "--sandbox", "box"]);
        let mut accepted = f
            .read(&format!("{export}/{path}"))
            .parse::<toml_edit::DocumentMut>()
            .unwrap();
        for (v, release) in accepted["versions"].as_table_mut().unwrap().iter_mut() {
            let v = v.get();
            release["url"] = toml_edit::value(format!("{}/test.inventory-{v}.forma", f.base));
        }
        f.set(&format!("site/{path}"), accepted.to_string());
        f.set(&format!("site/{file}"), artifact);
        if number == "1" {
            f.ok(&["add", "test.inventory", "--registry", &f.base]);
        } else {
            let before = f.read("forma.lock");
            f.ok(&["update", "test.inventory", "--dry-run"]);
            assert_eq!(before, f.read("forma.lock"));
            f.ok(&["update", "test.inventory"]);
        }
        assert!(f.read("forma.lock").contains(&digest));
        assert_eq!(
            f.read("resources/test.inventory/client/main.lua"),
            f.read("publisher/client/main.lua")
        );
        f.ok(&["install", "--frozen"]);
    }
}

#[test]
fn binding_changes_fail_before_resolution_across_commands() {
    let a = Fixture::new();
    let b = Fixture::new();
    a.release("lib", "1.0.0", "", false);
    a.ok(&["registry", "add", "studio", &a.base]);
    a.ok(&["add", "team.lib", "--registry", "studio"]);
    let lock = a.read("forma.lock");
    a.set(
        "experience.toml",
        a.read("experience.toml").replace(&a.base, &b.base),
    );
    for args in [
        &["install"][..],
        &["add", "team.lib"],
        &["install", "--locked"],
        &["install", "--offline"],
        &["outdated"],
        &["update"],
    ] {
        assert!(a.fail(args).contains("source changed"));
    }
    assert!(b.requests.lock().unwrap().is_empty());
    assert_eq!(lock, a.read("forma.lock"));
}
