#[path = "support/api.rs"]
mod api;
use forma::archive::Project;
use std::{
    fs,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
};
use tempfile::{TempDir, tempdir};

fn build() -> TempDir {
    let root = tempdir().unwrap();
    api::build(root.path());
    root
}

struct Lab {
    dir: TempDir,
    child: Child,
    origin: String,
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Lab {
    fn new() -> Self {
        Self::start(build(), true)
    }
    fn start(dir: TempDir, seed: bool) -> Self {
        if !dir.path().join("approved.json").exists() {
            api::sign(dir.path());
        }
        let mut child = Command::new(if cfg!(windows) { "python" } else { "python3" })
            .args(["-I", "tests/support/mock_api.py"])
            .arg(dir.path())
            .arg("--store")
            .arg(dir.path().join("objects"))
            .args((!seed).then_some("--no-seed"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut origin = String::new();
        BufReader::new(child.stdout.as_mut().unwrap())
            .read_line(&mut origin)
            .unwrap();
        let lab = Self {
            dir,
            child,
            origin: origin.trim().into(),
        };
        assert!(lab.origin.starts_with("http://127.0.0.1:"));
        lab
    }
    fn run(&self, user: &str, args: &[&str], success: bool) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_forma"))
            .current_dir(self.dir.path())
            .args(["api", "--registry", &self.origin])
            .args(args)
            .env("FORMA_API_TOKEN", format!("forma_mock_{user}"))
            .env("FORMA_API_ORIGIN", &self.origin)
            .env("FORMA_API_TRUST_DIR", self.dir.path().join("trust"))
            .env("FORMA_CACHE_DIR", self.dir.path().join("cache"))
            .output()
            .unwrap();
        let msg = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(out.status.success(), success, "{args:?} {msg}");
        assert!(!msg.contains("forma_mock_") && !msg.contains("panicked"));
        msg
    }
    fn ok(&self, user: &str, args: &[&str]) -> String {
        self.run(user, args, true)
    }
    fn fail(&self, user: &str, args: &[&str]) -> String {
        self.run(user, args, false)
    }
}

#[test]
fn identity_and_organization_permissions() {
    let l = Lab::new();
    assert!(l.ok("alice", &["status"]).contains("alice"));
    l.fail("invalid", &["status"]);
    assert!(l.ok("eve", &["search"]).is_empty());
    l.fail("eve", &["info", "studio.game"]);
    l.fail("bob", &["org", "invite", "studio", "eve"]);
    l.fail("alice", &["org", "remove", "studio", "alice"]);
    l.ok("eve", &["org", "create", "other"]);
    l.fail("eve", &["org", "create", "studio"]);
    l.ok(
        "alice",
        &["org", "invite", "studio", "eve", "--role", "developer"],
    );
    l.fail("eve", &["info", "studio.base"]);
    l.fail("bob", &["org", "accept", "studio"]);
    l.ok("eve", &["org", "accept", "studio"]);
    assert!(l.ok("eve", &["org", "list"]).contains("studio  developer"));
    assert!(
        l.ok("alice", &["org", "members", "studio"])
            .contains("eve  developer")
    );
    l.ok(
        "eve",
        &["install", "studio.game", "server", "--role", "server"],
    );
    assert!(
        !l.dir
            .path()
            .join("server/resources/studio.game/client")
            .exists()
    );
    l.ok("alice", &["org", "remove", "studio", "eve"]);
    l.fail(
        "eve",
        &[
            "install",
            "studio.game",
            "again",
            "--role",
            "server",
            "--locked",
            "server/forma.lock",
        ],
    );
    l.ok("eve", &["revoke"]);
    l.fail("eve", &["status"]);
}

#[test]
fn private_graph_is_role_bound_and_never_uses_public_cache() {
    let l = Lab::new();
    let root = l.dir.path();
    assert!(l.ok("bob", &["search", "game"]).contains("studio.game"));
    for role in ["server", "full"] {
        l.fail("bob", &["install", "studio.game", "denied", "--role", role]);
    }
    l.fail(
        "bob",
        &[
            "install",
            "studio.game",
            "denied",
            "--role",
            "client",
            "--offline",
        ],
    );
    assert!(!root.join("denied").exists());
    l.ok(
        "bob",
        &["install", "studio.game", "player", "--role", "client"],
    );
    let experience = fs::read_to_string(root.join("player/experience.toml")).unwrap();
    assert!(experience.contains("studio.game") && !experience.contains("forma_mock_"));
    let lock = fs::read_to_string(root.join("player/forma.lock")).unwrap();
    assert!(
        lock.contains("studio.base")
            && lock.contains("#client")
            && lock.contains(&l.origin)
            && !lock.contains("forma_mock_")
    );
    assert!(
        root.join("player/resources/studio.base/shared/main.lua")
            .exists()
    );
    assert!(
        root.join("player/resources/studio.game/ui/index.html")
            .exists()
    );
    assert!(!root.join("player/resources/studio.game/server").exists());
    l.ok(
        "bob",
        &[
            "install",
            "studio.game",
            "copy",
            "--role",
            "client",
            "--locked",
            "player/forma.lock",
        ],
    );
    l.fail(
        "alice",
        &[
            "install",
            "studio.game",
            "wrong",
            "--role",
            "full",
            "--locked",
            "player/forma.lock",
        ],
    );
    l.ok(
        "alice",
        &["install", "studio.game", "dev", "--role", "full"],
    );
    assert!(
        root.join("dev/resources/studio.game/server/config.toml")
            .exists()
    );
    l.fail(
        "alice",
        &["install", "studio.game", "player", "--role", "full"],
    );
    assert!(!root.join("cache").exists());
}

#[test]
fn reproducible_split_rejects_leaks() {
    let d = build();
    let root = d.path().join("game");
    let src = Project::load(&root).unwrap();
    assert_eq!(
        src.build_split(&root).unwrap(),
        src.build_split(&root).unwrap()
    );
    let client = fs::read(root.join("dist/studio.game-1.0.0-client.forma")).unwrap();
    let text = String::from_utf8_lossy(&client);
    for secret in [
        "server/",
        "private-test-region",
        "Internal notes",
        "server only",
    ] {
        assert!(!text.contains(secret));
    }
    let path = root.join("package.toml");
    let manifest = fs::read_to_string(&path).unwrap();
    for hidden in ["shared/private", "client/Server"] {
        fs::create_dir_all(root.join(hidden)).unwrap();
        fs::write(root.join(hidden).join("secret.lua"), "return 1").unwrap();
    }
    for bad in [
        manifest.replace("shared/common.lua", "shared/private/secret.lua"),
        manifest.replace("client/main.lua", "client/Server/secret.lua"),
        manifest.replace("client/main.lua", "server/main.lua"),
        manifest.replace("ui/index.html", "server/config.toml"),
    ] {
        fs::write(&path, bad).unwrap();
        assert!(
            Project::load(&root)
                .and_then(|p| p.build_split(&root))
                .is_err()
        );
    }
    fs::write(path, manifest).unwrap();
    fs::write(root.join("shared/common.lua"), "forma_mock_secret").unwrap();
    assert!(
        Project::load(&root)
            .and_then(|p| p.build_split(&root))
            .is_err()
    );
}

#[test]
fn direct_artifacts_require_current_access_and_bound_origin() {
    let l = Lab::new();
    let agent = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .build();
    let fetch = |role: &str| match agent
        .get(&format!(
            "{}/v1/artifacts/studio.game/1.0.0/{role}",
            l.origin
        ))
        .set("Authorization", "Bearer forma_mock_bob")
        .call()
    {
        Ok(r) => r.status(),
        Err(ureq::Error::Status(status, _)) => status,
        Err(e) => panic!("{e}"),
    };
    assert_eq!(fetch("full"), 404);
    assert_eq!(fetch("client"), 200);
    l.ok("alice", &["org", "remove", "studio", "bob"]);
    assert_eq!(fetch("client"), 404);
    let output = Command::new(env!("CARGO_BIN_EXE_forma"))
        .args(["api", "status", "--registry", &l.origin])
        .env("FORMA_API_TOKEN", "forma_mock_alice")
        .env("FORMA_API_ORIGIN", "http://127.0.0.1:1")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("scoped"));
}

const GAME: &str = "game/dist/studio.game-1.0.0-client.forma";
const BASE: &str = "base/dist/studio.base-1.0.0-client.forma";
#[test]
fn managed_objects_require_authorization_and_survive_restart() {
    let lab = Lab::start(build(), false);
    let install = ["install", "studio.game", "player", "--role", "client"];
    lab.fail("alice", &install);
    lab.fail("bob", &["upload", GAME]);
    lab.fail("eve", &["upload", GAME]);
    let root = lab.dir.path();
    assert_eq!(fs::read_dir(root.join("objects")).unwrap().count(), 0);
    for file in [GAME, BASE, GAME] {
        lab.ok("alice", &["upload", file]);
    }
    assert_eq!(fs::read_dir(root.join("objects")).unwrap().count(), 2);
    let dir = tempdir().unwrap();
    for name in ["objects", "trust", "approved.json"] {
        fs::rename(root.join(name), dir.path().join(name)).unwrap();
    }
    drop(lab);
    let restarted = Lab::start(dir, false);
    restarted.ok("bob", &install);
    let root = restarted.dir.path();
    let object = fs::read_dir(root.join("objects"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(&object, "damaged").unwrap();
    restarted.fail(
        "bob",
        &["install", "studio.game", "bad", "--role", "client"],
    );
    assert!(!root.join("bad").exists());
    assert_eq!(fs::read(object).unwrap(), b"damaged");
}

#[test]
fn marketplace_entitlement_only_grants_listed_client_graph() {
    let l = Lab::new();
    let offer = "studio.game";
    let install = ["marketplace", "install", offer, "player"];
    assert!(
        l.ok("eve", &["marketplace", "search", "games"])
            .contains(offer)
    );
    assert!(
        l.ok("eve", &["marketplace", "info", offer])
            .contains("fixture-v1")
    );
    l.fail("eve", &install);
    l.fail(
        "eve",
        &["marketplace", "acquire", offer, "--accept-license", "old"],
    );
    assert!(l.ok("eve", &["marketplace", "library"]).is_empty());
    for _ in 0..2 {
        l.ok(
            "eve",
            &[
                "marketplace",
                "acquire",
                offer,
                "--accept-license",
                "fixture-v1",
            ],
        );
    }
    assert!(l.ok("bob", &["marketplace", "library"]).is_empty());
    assert!(l.ok("eve", &["org", "list"]).is_empty());
    l.fail("eve", &["install", offer, "server", "--role", "server"]);
    l.fail("eve", &["install", offer, "full", "--role", "full"]);
    l.ok("eve", &install);
    assert!(
        l.dir
            .path()
            .join("player/resources/studio.base/shared/main.lua")
            .exists()
    );
    assert!(
        !l.dir
            .path()
            .join("player/resources/studio.game/server")
            .exists()
    );
    l.ok("eve", &["marketplace", "release", offer]);
    l.fail(
        "eve",
        &[
            "install",
            offer,
            "again",
            "--role",
            "client",
            "--locked",
            "player/forma.lock",
        ],
    );
    assert!(l.ok("eve", &["search"]).is_empty());
}

#[test]
fn detached_signatures_pin_key_and_exact_artifact() {
    let d = build();
    let run = |args: &[&str], success: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_forma"))
            .args(args)
            .current_dir(d.path())
            .output()
            .unwrap();
        assert_eq!(
            out.status.success(),
            success,
            "{args:?} {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["keygen", "keys"], true);
    run(&["keygen", "keys"], false);
    run(&["keygen", "other"], true);
    let sign = ["sign", GAME, "--key", "keys/signing.key"];
    run(&sign, true);
    run(&sign, false);
    let verify = ["verify", GAME, "--public-key", "keys/signing.pub"];
    run(&verify, true);
    run(
        &["verify", GAME, "--public-key", "other/signing.pub"],
        false,
    );
    run(
        &[
            "verify",
            "game/dist/studio.game-1.0.0-server.forma",
            "--public-key",
            "keys/signing.pub",
            "--signature",
            &format!("{GAME}.sig"),
        ],
        false,
    );
    let root = d.path().join("game");
    fs::write(root.join("client/main.lua"), "-- edited").unwrap();
    Project::load(&root).unwrap().build_split(&root).unwrap();
    run(&verify, false);
}

#[test]
fn store_rejects_replacement_and_corrupted_retries() {
    let l = Lab::new();
    let data = fs::read(l.dir.path().join(GAME)).unwrap();
    let object = l.dir.path().join("objects").join(format!(
        "{:x}",
        <sha2::Sha256 as sha2::Digest>::digest(&data)
    ));
    let mut altered = data.clone();
    altered[0] ^= 1;
    let agent = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .build();
    let url = format!("{}/v1/artifacts/studio.game/1.0.0/client", l.origin);
    assert!(matches!(
        agent
            .put(&url)
            .set("Authorization", "Bearer forma_mock_alice")
            .send_bytes(&altered),
        Err(ureq::Error::Status(409, _))
    ));
    assert_eq!(fs::read(&object).unwrap(), data);
    fs::write(&object, &altered).unwrap();
    l.fail("alice", &["upload", GAME]);
    assert_eq!(fs::read(object).unwrap(), altered);
}

#[test]
fn exact_private_requests_do_not_float() {
    let l = Lab::new();
    l.ok(
        "bob",
        &["install", "studio.base@1.0.0", "exact", "--role", "client"],
    );
    let text = fs::read_to_string(l.dir.path().join("exact/forma.lock")).unwrap();
    assert!(text.contains("=1.0.0"));
    l.fail(
        "bob",
        &[
            "install",
            "studio.base@1.0.0+different",
            "wrong",
            "--role",
            "client",
        ],
    );
}

#[test]
fn offline_check_validates_private_artifact_origins() {
    let lab = Lab::new();
    lab.ok(
        "bob",
        &["install", "studio.game", "player", "--role", "client"],
    );
    let root = lab.dir.path().join("player");
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_forma"))
            .current_dir(&root)
            .env("FORMA_DATA_DIR", lab.dir.path().join(".test-data"))
            .args(["check", "--offline", "--json"])
            .output()
            .unwrap()
    };
    let out = check();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let path = root.join("forma.lock");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(path, text.replace("/artifacts/", "/unrelated/")).unwrap();
    assert!(!check().status.success());
}
