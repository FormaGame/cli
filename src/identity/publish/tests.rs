use super::super::AuthenticationProvider;
use super::*;
use crate::test_publisher::{MANIFEST, SCRIPT};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{BufRead, BufReader, Read},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};
use tempfile::{TempDir, tempdir};
const ADVANCED: &str = "cccccccccccccccccccccccccccccccccccccccc";
const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const COMMIT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PATH: &str = "packages/test/inventory.toml";
const TOKEN: &str = "mock-only-token";
const ID: &str = "test.inventory@1.0.0";

#[derive(Default)]
struct State {
    release: bool,
    assets: Vec<Value>,
    head: Option<String>,
    proposal: Option<String>,
    accepted: Option<String>,
    pr: Option<&'static str>,
    fail: Option<&'static str>,
    lose_response: Option<&'static str>,
    writes: Vec<String>,
    denied: bool,
    unrelated: bool,
    race: bool,
    advanced: bool,
}
fn contents(text: &Option<String>) -> (u16, Value) {
    match text {
        Some(text) => (
            200,
            json!({"path":PATH,"type":"file","encoding":"base64","sha":BASE,"content":STANDARD.encode(text)}),
        ),
        None => (404, json!({})),
    }
}
impl State {
    fn reply(&mut self, method: &str, path: &str, data: &[u8], auth: bool) -> (u16, Value) {
        assert!(!path.contains(TOKEN));
        assert_eq!(auth, path.starts_with("/repos/") || path == "/user");
        let release = json!({"id":17,"draft":false,"tag_name":"v1.0.0","published_at":"2026-01-01T00:00:00Z"});
        if method != "GET" {
            self.writes.push(format!("{method} {path}"));
            if self.fail.is_some_and(|key| path.contains(key)) {
                self.fail = None;
                return (503, json!({"message":TOKEN}));
            }
        }
        if path == "/user" {
            return (200, json!({"login":"example-owner","id":12345678}));
        }
        if path.ends_with("/registry.toml") {
            return (200, json!(crate::test_identity::CONFIG));
        }
        if path.ends_with("/namespaces/test.toml") {
            let mut text = crate::test_identity::RECORD.to_owned();
            if self.denied {
                text = text.replace("12345678", "999");
            }
            return (200, json!(text));
        }
        if path == "/repos/FormaGame/registry" {
            return (200, json!({"id":1,"default_branch":"main"}));
        }
        if path == "/repos/example-owner/registry" {
            return (
                200,
                json!({"id":2,"fork":true,"parent":{"id":1},"owner":{"id":12345678}}),
            );
        }
        if path == "/repos/example-owner/fixture-inventory" {
            return (
                200,
                json!({"private":false,"archived":false,"permissions":{"push":true},"full_name":"example-owner/fixture-inventory","default_branch":"main"}),
            );
        }
        if path.contains("/compare/") {
            return (
                200,
                json!({"merge_base_commit":{"sha":BASE},"ahead_by":u8::from(self.head.as_deref()==Some(COMMIT))}),
            );
        }
        if self.advanced && path == "/repos/FormaGame/registry/commits/main" {
            return (200, json!({"sha":ADVANCED}));
        }
        if path.ends_with("/commits/main") {
            return (200, json!({"sha":BASE}));
        }
        if path.starts_with("/repos/FormaGame/registry/contents/") {
            return contents(&self.accepted);
        }
        if path.contains("/pulls?") {
            let label = path.split("head=").nth(1).unwrap();
            return (
                200,
                if let Some(state) = self.pr {
                    json!([{"state":state,"number":73,"head":{"label":label},"base":{"ref":"main"}}])
                } else {
                    json!([])
                },
            );
        }
        if path.contains("/releases/tags/") {
            return (if self.release { 200 } else { 404 }, release);
        }
        if path.ends_with("/releases") {
            assert!(!self.release);
            self.release = true;
            return (201, release);
        }
        if path.contains("/assets?per_page=") {
            return (200, json!(self.assets));
        }
        if let Some((_, name)) = path.split_once("/assets?name=") {
            assert!(!self.assets.iter().any(|a| a["name"] == name));
            let asset = json!({"name":name,"size":data.len(),"state":"uploaded","digest":format!("sha256:{}",crate::cache::digest(data)),
            "browser_download_url":format!("https://github.com/example-owner/fixture-inventory/releases/download/v1.0.0/{name}")});
            if name.ends_with(".forma") {
                Project::inspect_bytes(data).unwrap();
            } else {
                assert_eq!(
                    std::str::from_utf8(data).unwrap(),
                    format!(
                        "{}  test.inventory-1.0.0.forma\n",
                        &self.assets[0]["digest"].as_str().unwrap()[7..]
                    )
                );
            }
            self.assets.push(asset.clone());
            if self.race && self.assets.len() == 2 {
                self.accepted = self.proposal.clone();
            }
            return (201, asset);
        }
        if path.contains("/git/ref/heads/") {
            return (
                if self.head.is_some() { 200 } else { 404 },
                json!({"object":{"sha":self.head}}),
            );
        }
        if path.ends_with("/git/refs") {
            assert!(self.head.is_none());
            self.head = Some(BASE.into());
            return (201, json!({}));
        }
        if path.ends_with(&format!("/contents/{PATH}")) {
            let body: Value = serde_json::from_slice(data).unwrap();
            assert_eq!(body.get("sha").is_some(), self.accepted.is_some());
            self.proposal = Some(
                String::from_utf8(STANDARD.decode(body["content"].as_str().unwrap()).unwrap())
                    .unwrap(),
            );
            self.head = Some(COMMIT.into());
            return (200, json!({"commit":{"sha":COMMIT}}));
        }
        if path.ends_with(&format!("/commits/{COMMIT}")) {
            let name = if self.unrelated {
                "registry.toml"
            } else {
                PATH
            };
            return (
                200,
                json!({"parents":[{"sha":BASE}],"files":[{"filename":name,"status":"added"}]}),
            );
        }
        if path.contains("/contents/") {
            return contents(&self.proposal);
        }
        if path.ends_with("/pulls") {
            assert!(self.pr.is_none());
            self.pr = Some("open");
            return (201, json!({"number":73}));
        }
        panic!("unexpected request {method} {path}");
    }
}
use crate::archive::Project;
struct Fixture {
    dir: TempDir,
    addr: String,
    state: Arc<Mutex<State>>,
    server: Option<thread::JoinHandle<()>>,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("client")).unwrap();
        fs::write(dir.path().join("package.toml"), MANIFEST).unwrap();
        fs::write(dir.path().join("client/main.lua"), SCRIPT).unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap().to_string();
        let state = Arc::new(Mutex::new(State::default()));
        let data = Arc::clone(&state);
        let handle = thread::spawn(move || {
            for connection in server.incoming() {
                let mut socket = connection.unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let mut words = line.split_whitespace();
                let method = words.next().unwrap();
                let path = words.next().unwrap();
                let mut len = 0;
                let mut auth = false;
                for header in reader.by_ref().lines() {
                    let h = header.unwrap().to_lowercase();
                    if h.is_empty() {
                        break;
                    }
                    if let Some(n) = h.strip_prefix("content-length: ") {
                        len = n.parse().unwrap();
                    }
                    if h.starts_with("authorization:") {
                        auth = true;
                    }
                }
                let mut bytes = vec![0; len];
                reader.read_exact(&mut bytes).unwrap();
                let mut state = data.lock().unwrap();
                let (code, value) = state.reply(method, path, &bytes, auth);
                if method != "GET"
                    && state
                        .lose_response
                        .is_some_and(|marker| path.contains(marker))
                {
                    state.lose_response = None;
                    continue;
                }
                drop(state);
                let body = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                write!(
                    socket,
                    "HTTP/1.1 {code} Mock\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        Self {
            dir,
            addr,
            state,
            server: Some(handle),
        }
    }
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }
    fn run(&self, resume: bool, dry_run: bool, query: bool) -> Result<Value> {
        let github = Github::mock(&format!("http://{}", self.addr));
        let user = github.account(TOKEN)?;
        let api = Session {
            github: &github,
            token: TOKEN,
            user: &user,
            cache: Some(self.dir.path()),
        };
        let dir = self.dir.path();
        if query {
            return status(&api, ID, Some(dir));
        }
        let plan = Plan::build(dir, false)?;
        publish(
            &api,
            &Args {
                resume,
                dry_run,
                yes: true,
                ..Args::default()
            },
            dir,
            &plan,
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = TcpStream::connect(&self.addr);
        if !thread::panicking() {
            self.server.take().unwrap().join().unwrap();
        }
    }
}
#[test]
fn dry_run_authorization_submission_and_acceptance() {
    let f = Fixture::new();
    f.state().denied = true;
    assert!(
        f.run(false, false, false)
            .unwrap_err()
            .to_string()
            .contains("permission")
    );
    f.state().denied = false;
    assert_eq!(f.run(false, true, false).unwrap()["status"], "Dry run");
    assert!(f.state().writes.is_empty());
    assert!(!f.dir.path().join(".forma").exists());
    let result = f.run(false, false, false).unwrap();
    assert_eq!(result["status"], "Pending review");
    assert_eq!(
        f.run(false, false, true).unwrap()["status"],
        "Pending review"
    );
    let count = f.state().writes.len();
    f.run(true, false, false).unwrap();
    assert_eq!(f.state().writes.len(), count);
    f.state().pr = Some("closed");
    assert_eq!(f.run(false, false, true).unwrap()["status"], "Rejected");
    let text = f.state().proposal.clone().unwrap();
    assert!(!text.contains(TOKEN));
    f.state().accepted = Some(text);
    assert_eq!(f.run(false, false, true).unwrap()["status"], "Published");
    assert!(
        f.run(false, false, false)
            .unwrap_err()
            .to_string()
            .contains("immutable")
    );
    assert_eq!(f.state().writes.len(), count);
}

#[test]
fn recovers_after_each_interrupted_write() {
    for failure in [
        "/releases",
        "assets?name=test.inventory-1.0.0.forma",
        ".sha256",
        "/git/refs",
        "/contents/",
        "/pulls",
    ] {
        let f = Fixture::new();
        f.state().fail = Some(failure);
        let error = f.run(false, false, false).unwrap_err();
        assert!(!format!("{error:#}").contains(TOKEN));
        assert_eq!(
            f.run(true, false, false).unwrap()["status"],
            "Pending review"
        );
        let s = f.state();
        assert_eq!(s.assets.len(), 2);
        assert_eq!(s.writes.len(), 7, "failure at {failure}");
    }
}

#[test]
fn refuses_changed_build_assets_and_unrelated_changes() {
    let f = Fixture::new();
    f.state().fail = Some(".sha256");
    f.run(false, false, false).unwrap_err();
    let count = f.state().writes.len();
    f.state().assets[0]["digest"] = json!("sha256:other");
    assert!(
        f.run(true, false, false)
            .unwrap_err()
            .to_string()
            .contains("conflicting")
    );
    fs::write(f.dir.path().join("client/main.lua"), "changed").unwrap();
    assert!(
        f.run(true, false, false)
            .unwrap_err()
            .to_string()
            .contains("different build")
    );
    assert_eq!(f.state().writes.len(), count);
    let other = Fixture::new();
    other.state().unrelated = true;
    other.run(false, false, false).unwrap_err();
    assert!(other.state().pr.is_none());
}

#[test]
fn concurrent_registration_stops_before_branch() {
    let f = Fixture::new();
    let plan = Plan::build(f.dir.path(), false).unwrap();
    f.state().proposal = Some(
        plan.metadata(None, "12345678", "2026-01-01T00:00:00Z")
            .unwrap(),
    );
    f.state().race = true;
    assert!(
        f.run(false, false, false)
            .unwrap_err()
            .to_string()
            .contains("claimed")
    );
    assert!(f.state().head.is_none());
}

#[test]
fn subsequent_version_retains_history() {
    let f = Fixture::new();
    f.run(false, false, false).unwrap();
    let text = f.state().proposal.clone().unwrap();
    let older = text
        .replace("1.0.0", "0.9.0")
        .replace("yanked = false", "yanked = true");
    let g = Fixture::new();
    g.state().accepted = Some(older.clone());
    g.run(false, false, false).unwrap();
    let new: toml::Value = toml::from_str(g.state().proposal.as_ref().unwrap()).unwrap();
    let previous: toml::Value = toml::from_str(&older).unwrap();
    assert_eq!(new["versions"]["0.9.0"], previous["versions"]["0.9.0"]);
    assert!(new["versions"].get("1.0.0").is_some());
}

#[test]
fn lost_write_response_is_reconciled_without_duplicate_writes() {
    for key in [
        "/releases",
        ".forma",
        ".sha256",
        "/git/refs",
        "/contents/",
        "/pulls",
    ] {
        let f = Fixture::new();
        f.state().lose_response = Some(key);
        f.run(false, false, false).unwrap_err();
        assert_eq!(
            f.run(true, false, false).unwrap()["status"],
            "Pending review"
        );
        assert_eq!(f.state().writes.len(), 6, "lost response for {key}");
        let path = f
            .dir
            .path()
            .join(".forma")
            .join(format!("{}.toml", branch("test.inventory", "1.0.0")));
        assert!(!fs::read_to_string(path).unwrap().contains(TOKEN));
    }
}

#[test]
fn interrupted_release_cannot_be_replaced() {
    let f = Fixture::new();
    f.state().fail = Some(".sha256");
    f.run(false, false, false).unwrap_err();
    f.state().release = false;
    let count = f.state().writes.len();
    assert!(
        f.run(true, false, false)
            .unwrap_err()
            .to_string()
            .contains("missing or replaced")
    );
    assert_eq!(f.state().writes.len(), count);
}

#[test]
fn noninteractive_requires_explicit_confirmation() {
    let args = Args {
        non_interactive: true,
        ..Default::default()
    };
    assert!(confirm(&args, &json!({})).is_err());
}

#[test]
fn unrelated_registry_advances_do_not_break_recovery() {
    for key in ["/git/refs", "/contents/"] {
        let f = Fixture::new();
        f.state().lose_response = Some(key);
        f.run(false, false, false).unwrap_err();
        f.state().advanced = true;
        assert_eq!(
            f.run(true, false, false).unwrap()["status"],
            "Pending review"
        );
        assert_eq!(f.state().writes.len(), 6);
    }
}

#[test]
fn pending_recovery_rechecks_assets_history_and_complete_record() {
    let f = Fixture::new();
    f.run(false, false, false).unwrap();
    let count = f.state().writes.len();
    let original = f.state().proposal.clone().unwrap();
    f.state().proposal = Some(original.replace("github:12345678", "github:77"));
    assert!(f.run(true, false, false).is_err());
    f.state().proposal = Some(original);
    f.state().unrelated = true;
    assert!(f.run(true, false, false).is_err());
    f.state().unrelated = false;
    f.state().assets.pop();
    assert!(f.run(true, false, false).is_err());
    assert_eq!(f.state().writes.len(), count);
}
