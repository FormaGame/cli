use super::*;
use crate::cache::Cache;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};

use crate::test_identity::{CONFIG, RECORD};
const INDEX: &str = "schema=1\nnamespaces=['test']";
const DEVICE: &str = r#"{"device_code":"mock-device","user_code":"ABC-DEF","verification_uri":"https://github.com/login/device","expires_in":900,"interval":1}"#;
const ACCESS: &str =
    r#"{"access_token":"fixture-token","scope":"public_repo","token_type":"bearer"}"#;
const USER: &str = r#"{"login":"renamed","id":12345678}"#;
const SHA: &str = "0123456789012345678901234567890123456789";

struct Request {
    method: String,
    path: String,
    bearer: bool,
    body: String,
}
// A sequential HTTP fixture. A failed assertion must not leave the server
// waiting forever for the rest of a scripted sequence.
struct Mock {
    url: String,
    requests: Arc<Mutex<Vec<Request>>>,
    handle: Option<thread::JoinHandle<()>>,
    dir: tempfile::TempDir,
}
impl Mock {
    fn new(responses: Vec<(u16, &'static str)>) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            for (code, data) in responses {
                let (mut socket, _) = server.accept().unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                let mut fields = line.split_whitespace();
                let method = fields.next().unwrap().into();
                let path = fields.next().unwrap().into();
                let mut len = 0;
                let mut bearer = false;
                for header in reader.by_ref().lines() {
                    let h = header.unwrap().to_lowercase();
                    if h.is_empty() {
                        break;
                    }
                    if let Some(n) = h.strip_prefix("content-length: ") {
                        len = n.parse().unwrap();
                    }
                    if h.starts_with("authorization:") {
                        bearer = true;
                    }
                }
                let mut bytes = vec![0; len];
                reader.read_exact(&mut bytes).unwrap();
                seen.lock().unwrap().push(Request {
                    method,
                    path,
                    bearer,
                    body: String::from_utf8(bytes).unwrap(),
                });
                write!(socket,"HTTP/1.1 {code} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len()).unwrap();
            }
        });
        Self {
            url,
            requests,
            handle: Some(handle),
            dir: tempfile::tempdir().unwrap(),
        }
    }
    fn registry(&self) -> Result<Registry> {
        Registry::with_cache(&self.url, false, Cache::at(self.dir.path())?)
    }
    fn github(&self) -> Github {
        Github::mock(&self.url)
    }
}
impl Drop for Mock {
    fn drop(&mut self) {
        let _ = TcpStream::connect(self.url.trim_start_matches("http://"));
        self.handle.take().unwrap().join().unwrap();
    }
}

#[derive(Default)]
struct Memory(RefCell<BTreeMap<String, Token>>);
impl CredentialStore for Memory {
    fn read(&self, s: &str) -> Result<Option<Token>> {
        Ok(self.0.borrow().get(s).cloned())
    }
    fn save(&self, s: &str, t: &str) -> Result<()> {
        self.0.borrow_mut().insert(s.into(), Token::new(t.into()));
        Ok(())
    }
    fn clear(&self, s: &str) -> Result<()> {
        self.0.borrow_mut().remove(s);
        Ok(())
    }
}
struct Device(Github);
impl AuthenticationProvider for Device {
    fn authorize(&self, claims: bool) -> Result<Token> {
        self.0.device("client".into(), claims, |_| {})
    }
    fn account(&self, t: &str) -> Result<Account> {
        self.0.account(t)
    }
}
fn user(id: &str) -> Account {
    Account {
        provider: "github".into(),
        account_id: id.into(),
        username: Some("renamed".into()),
    }
}

#[test]
fn device_login_and_scoped_logout() {
    let mock = Mock::new(vec![
        (200, DEVICE),
        (200, r#"{"error":"authorization_pending"}"#),
        (200, r#"{"error":"slow_down"}"#),
        (200, ACCESS),
        (200, USER),
    ]);
    let store = Memory::default();
    let account = login(&Device(mock.github()), &store, "one", None, false, true).unwrap();
    assert!(account.same(&user("12345678")));
    assert!(store.read("one").unwrap().is_some());
    assert!(store.read("two").unwrap().is_none());
    store.clear("one").unwrap();
    assert!(store.read("one").unwrap().is_none());
    let log = mock.requests.lock().unwrap();
    assert_eq!(log[0].path, "/login/device/code");
    assert!(log[0].body.contains("scope=public_repo"));
    assert!(log[1].body.contains("device_code=mock-device"));
    assert!(log[..4].iter().all(|r| !r.bearer));
    assert!(log[4].bearer && log[4].path == "/user");
}
#[test]
fn ci_missing_revoked_and_ephemeral() {
    let mock = Mock::new(vec![(401, "fixture-token"), (200, USER)]);
    let store = Memory::default();
    let provider = mock.github();
    assert!(login(&provider, &store, "one", None, true, false).is_err());
    let token = || Some(Token::new("fixture-token".into()));
    let err = login(&provider, &store, "one", token(), true, false)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("revoked") && !err.contains("fixture-token"));
    login(&provider, &store, "one", token(), true, false).unwrap();
    assert!(store.read("one").unwrap().is_none());
}

#[test]
fn expired_device_never_replaces_saved_credential() {
    let mock = Mock::new(vec![(200, DEVICE), (200, r#"{"error":"expired_token"}"#)]);
    let store = Memory::default();
    store.save("one", "old").unwrap();
    assert!(login(&Device(mock.github()), &store, "one", None, false, false).is_err());
    assert_eq!(store.read("one").unwrap().unwrap().as_str(), "old");
    assert!(
        !mock.requests.lock().unwrap()[0]
            .body
            .contains("public_repo")
    );
}

#[test]
fn roles_use_ids_and_trusted_status() {
    let mock = Mock::new(vec![
        (200, CONFIG),
        (200, INDEX),
        (200, RECORD),
        (200, RECORD),
    ]);
    let reg = mock.registry().unwrap();
    namespace::list(&reg, &user("12345678")).unwrap();
    let record = namespace::lookup(&reg, "test").unwrap();
    assert_eq!(record.permission(&user("12345678")).unwrap(), "Owner");
    assert_eq!(record.permission(&user("87654321")).unwrap(), "Maintainer");
    assert!(record.permission(&user("13579")).is_err());
    let mut impostor = user("99");
    impostor.username = Some("example-owner".into());
    assert!(record.permission(&impostor).is_err());
    let suspended: namespace::Record =
        toml::from_str(&RECORD.replace("active", "suspended")).unwrap();
    assert!(suspended.permission(&user("12345678")).is_err());
    let duplicate: namespace::Record =
        toml::from_str(&RECORD.replace("87654321", "12345678")).unwrap();
    assert!(duplicate.validate("test").is_err());
    assert!(record.validate("other").is_err());
    assert!(mock.requests.lock().unwrap().iter().all(|r| !r.bearer));
}

#[test]
fn claims_fail_closed() {
    let mock = Mock::new(vec![(200, CONFIG), (200, RECORD), (500, "failure")]);
    let mut reg = mock.registry().unwrap();
    reg.reserved.push("policy".into());
    for id in ["forma", "formagame", "policy", "Bad", "test", "unavailable"] {
        assert!(namespace::proposal(&reg, id, &user("42")).is_err());
    }
    assert_eq!(mock.requests.lock().unwrap().len(), 3);
}

#[test]
fn claim_creates_only_one_ownership_record_and_pr() {
    let service = Mock::new(vec![
        (200, r#"{"id":7,"default_branch":"main"}"#),
        (200, r#"{"sha":"0123456789012345678901234567890123456789"}"#),
        (200, CONFIG),
        (404, "missing"),
        (
            200,
            r#"{"id":9,"parent":{"id":7},"owner":{"id":42},"fork":true}"#,
        ),
        (201, "{}"),
        (
            201,
            r#"{"content":{"path":"namespaces/studio.toml"},"commit":{"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","parents":[{"sha":"0123456789012345678901234567890123456789"}]}}"#,
        ),
        (
            200,
            r#"{"object":{"sha":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}}"#,
        ),
        (201, r#"{"number":12}"#),
    ]);
    let number = namespace::submit(
        &service.github(),
        "fixture-token",
        &user("42"),
        "studio",
        |sha| {
            assert_eq!(sha, SHA);
            service.registry()
        },
    )
    .unwrap();
    assert_eq!(number, 12);
    let log = service.requests.lock().unwrap();
    assert!(!log[2].bearer && !log[3].bearer);
    assert_eq!(log[3].path, "/namespaces/studio.toml");
    assert_eq!(log[5].path, "/repos/renamed/registry/git/refs");
    assert_eq!(log[6].method, "PUT");
    assert_eq!(
        log[6].path,
        "/repos/renamed/registry/contents/namespaces/studio.toml"
    );
    let upload: Value = serde_json::from_str(&log[6].body).unwrap();
    assert!(upload.get("sha").is_none());
    let bytes = STANDARD
        .decode(upload["content"].as_str().unwrap())
        .unwrap();
    let record: namespace::Record = toml::from_str(std::str::from_utf8(&bytes).unwrap()).unwrap();
    record.validate("studio").unwrap();
    assert_eq!(record.permission(&user("42")).unwrap(), "Owner");
    assert_eq!(log[8].path, "/repos/FormaGame/registry/pulls");
    assert_eq!(log[8].method, "POST");
    assert!(log.iter().all(|r| !r.body.contains("fixture-token")));
    assert_eq!(
        json!("main"),
        serde_json::from_str::<Value>(&log[8].body).unwrap()["base"]
    );
}

#[test]
fn claims_reject_unrelated_forks_before_writing() {
    let service = Mock::new(vec![
        (200, r#"{"id":7,"default_branch":"main"}"#),
        (200, r#"{"sha":"0123456789012345678901234567890123456789"}"#),
        (200, CONFIG),
        (404, "missing"),
        (
            200,
            r#"{"id":9,"parent":{"id":8},"owner":{"id":42},"fork":true}"#,
        ),
    ]);
    let err = namespace::submit(
        &service.github(),
        "fixture-token",
        &user("42"),
        "studio",
        |_| service.registry(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("untrusted registry fork"));
    assert!(
        service
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|r| r.method == "GET")
    );
}

#[test]
fn provider_failure_does_not_expose_a_token_or_response_body() {
    let service = Mock::new(vec![(403, "fixture-token: private response")]);
    let message = service
        .github()
        .account("fixture-token")
        .err()
        .unwrap()
        .to_string();
    assert!(message.contains("denied"));
    assert!(!message.contains("fixture-token") && !message.contains("private response"));
}

#[test]
fn forma_login_only_stores_a_verified_token_under_the_api_origin() {
    let mock = Mock::new(vec![(401, "{}"), (200, r#"{"account":"alice"}"#)]);
    let base = api::endpoint(&mock.url).unwrap();
    let store = Memory::default();
    assert!(
        api::login(
            base.clone(),
            Token::new("forma_mock_invalid".into()),
            &store
        )
        .is_err()
    );
    assert!(store.read(base.as_str()).unwrap().is_none());
    api::login(
        base.clone(),
        Token::new("forma_mock_alice\n".into()),
        &store,
    )
    .unwrap();
    assert!(store.read(base.as_str()).unwrap().unwrap().as_str() == "forma_mock_alice");
    assert!(store.read(&mock.url).unwrap().is_none());
    let requests = mock.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|r| r.bearer && r.path == "/v1/me" && r.body.is_empty())
    );
}
