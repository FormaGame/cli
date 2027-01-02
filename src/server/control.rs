use super::*;
use platform::Stream;

#[derive(Clone, Copy)]
pub enum Action {
    Start,
    Stop,
    Restart,
    Ensure,
    Reload,
}
impl Action {
    fn name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Ensure => "ensure",
            Self::Reload => "reload",
        }
    }
}
#[derive(Clone)]
pub enum Operation {
    /// Opt into admission.1 for one authorized transaction. Supply the exact
    /// generation and target from the same instance. No mutation is retried.
    Admission {
        method: String,
        body: Value,
    },
    Health,
    Stats,
    Players,
    Kick(String, String),
    Validate(String),
    Status,
    Readiness,
    Logs(u64),
    Resources,
    Refresh,
    Manage(Action, String),
    Shutdown,
    Restart,
}
/// Schema-validated native denial. No remote text, paths or stack traces.
#[derive(Debug)]
pub struct Rejection {
    pub method: String,
    pub code: String,
}
impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hint = match self.code.as_str() {
            "not_found" => "check the target identifier and current server state",
            "conflict" => "generation changed. Review the current resource list before retrying",
            "restart_required" => {
                "live reload is unavailable for this change. Drain and restart the server"
            }
            "reload_failed" => "reload failed. Check native logs and readiness before continuing",
            "timeout" => "outcome unknown. Inspect status before retrying",
            _ => "check status and permissions before retrying",
        };
        write!(f, "server rejected {} ({}). {hint}", self.method, self.code)
    }
}
impl std::error::Error for Rejection {}
struct Session {
    stream: Box<dyn Stream>,
    instance: String,
    id: u64,
    methods: Vec<Value>,
    deadline: Instant,
}
impl Session {
    fn call(&mut self, method: &str, body: Value) -> Result<Value> {
        ensure!(
            method == "hello" || self.methods.iter().any(|m| m == method),
            "unsupported or unauthorized method {method}. Check native operator permissions"
        );
        self.id += 1;
        let timeout = self
            .deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(if method == "hello" { 10000 } else { 30000 }) as u64;
        if timeout == 0 {
            return Err(anyhow::Error::new(Failure::Timeout)
                .context("control deadline reached. Re-query before retrying"));
        }
        let request = json!({"v":1,"method":method,"kind":"request","instance":self.instance,"body":body,"id":self.id,"timeoutMs":timeout});
        schema::check(&schema::CONTROL, &request, "control request")?;
        let bytes = serde_json::to_vec(&request)?;
        ensure!(bytes.len() <= 65536, "oversize request");
        let until = Instant::now() + Duration::from_millis(timeout);
        self.stream.write_all(&(bytes.len() as u32).to_le_bytes())?;
        self.stream.write_all(&bytes)?;
        self.stream.flush()?;
        let mut prefix = [0; 4];
        self.stream.read_exact(&mut prefix)?;
        let len = u32::from_le_bytes(prefix);
        ensure!((1..=65536).contains(&len), "invalid reply length");
        let mut data = vec![0; len as usize];
        self.stream.read_exact(&mut data)?;
        if Instant::now() >= until || Instant::now() >= self.deadline {
            return Err(anyhow::Error::new(Failure::Timeout).context("late result. Re-query state"));
        }
        let reply = object(&data).map_err(|_| anyhow::anyhow!("malformed reply"))?;
        schema::check(&schema::CONTROL, &reply, "control reply")?;
        ensure!(
            ["v", "id", "method", "instance"]
                .iter()
                .all(|&k| request[k] == reply[k])
                && reply["kind"] != "request",
            "uncorrelated control response"
        );
        if reply["kind"] == "error" {
            return Err(Rejection {
                method: method.into(),
                code: reply["code"].as_str().unwrap().into(),
            }
            .into());
        }
        let b = &reply["body"];
        match method {
            "hello" => {
                self.methods = b["methods"].as_array().unwrap().clone();
                ensure!(
                    self.methods.iter().all(|m| schema::CONTROL["oneOf"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|f| &f["properties"]["method"]["const"] == m)),
                    "unrecognized protocol method"
                );
            }
            "readiness" => ensure!(
                b["ready"] == (b["state"] == "ready"),
                "inconsistent readiness"
            ),
            "status" => ensure!(
                b["players"].as_u64() <= b["capacity"].as_u64(),
                "invalid occupancy"
            ),
            "players.list" => {
                for key in ["player", "connection"] {
                    let mut seen = std::collections::HashSet::new();
                    ensure!(
                        b["players"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .all(|v| seen.insert(&v[key])),
                        "duplicate player or connection identity"
                    );
                }
            }
            "config.validate" => ensure!(
                b["valid"] == b["issues"].as_array().unwrap().is_empty(),
                "inconsistent validation result"
            ),
            "logs.read" => {
                let mut after = body["after"].as_u64().unwrap();
                for r in b["records"].as_array().unwrap() {
                    let n = r["sequence"].as_u64().unwrap();
                    ensure!(n > after, "out of order logs");
                    after = n;
                }
            }
            "resources.manage" if body["action"] == "refresh" => {
                ensure!(b["generation"] == 0, "unexpected refresh generation")
            }
            _ => {}
        }
        Ok(b.clone())
    }
    fn list(&mut self) -> Result<Vec<Value>> {
        let mut all: Vec<Value> = vec![];
        loop {
            let b = self.call("resources.list", json!({"offset":all.len()}))?;
            let page = b["resources"].as_array().unwrap();
            for r in page {
                ensure!(
                    all.len() < 256
                        && all
                            .last()
                            .is_none_or(|prev| prev["resource"].as_str() < r["resource"].as_str()),
                    "inconsistent resource pages"
                );
                all.push(r.clone());
            }
            if page.len() < 64 {
                return Ok(all);
            }
        }
    }
}
fn admission_method(method: &str) -> bool {
    matches!(
        method,
        "admission.capabilities"
            | "admission.status"
            | "admission.players"
            | "admission.queue"
            | "admission.remove"
            | "admission.maintenance"
            | "admission.reserved"
            | "bans.list"
            | "bans.add"
            | "bans.remove"
            | "whitelist.list"
            | "whitelist.add"
            | "whitelist.remove"
            | "priority.list"
            | "priority.add"
            | "priority.remove"
    )
}
fn admission_reply(method: &str, request: &Value, b: &Value, methods: &[Value]) -> Result<()> {
    use std::collections::BTreeSet;
    let n = |key: &str| b[key].as_u64().unwrap();
    match method {
        "admission.capabilities" => {
            let expected: BTreeSet<_> = methods
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| admission_method(s))
                .collect();
            ensure!(
                expected
                    == b["methods"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(Value::as_str)
                        .collect(),
                "negotiated method set changed"
            );
        }
        "admission.status" => {
            ensure!(
                n("connected") + n("held") + n("entering") + n("free") == n("capacity")
                    && n("reserved") <= n("capacity"),
                "inconsistent capacity"
            );
            ensure!(
                b["identity"] == "verified"
                    || b["verificationAvailable"] == false && b["visibility"] != "public",
                "inconsistent identity"
            );
            let (host, port) = b["address"]
                .as_str()
                .unwrap()
                .split('#')
                .next()
                .unwrap()
                .rsplit_once(':')
                .context("missing port")?;
            ensure!(port.parse::<u16>()? > 0, "invalid port");
            if host.contains(':') {
                host.strip_prefix('[')
                    .and_then(|v| v.strip_suffix(']'))
                    .context("expected IPv6 brackets")?
                    .parse::<std::net::Ipv6Addr>()?;
            } else {
                ensure!(super::valid_host(host), "invalid address");
            }
        }
        _ if request.get("offset").is_some() => {
            let offset = request["offset"].as_u64().unwrap();
            let rows = ["players", "tickets", "records"]
                .iter()
                .find_map(|k| b[*k].as_array())
                .context("missing page")?;
            ensure!(
                request["generation"] == b["generation"]
                    && n("total")
                        .checked_sub(offset)
                        .is_some_and(|left| left.min(32) == rows.len() as u64),
                "inconsistent admission page"
            );
            for key in ["player", "connection", "ticket", "id"] {
                let mut seen = BTreeSet::new();
                for value in rows.iter().filter_map(|r| r.get(key)) {
                    ensure!(
                        seen.insert(value.as_str().unwrap()),
                        "duplicate admission target"
                    );
                }
            }
            let mut previous = None;
            for (idx, row) in rows.iter().enumerate() {
                if method == "admission.queue" {
                    ensure!(
                        row["position"] == offset + idx as u64 + 1,
                        "unexpected ticket position"
                    );
                    continue;
                }
                let key = if method == "bans.list" {
                    ensure!(
                        row["action"] == "ban"
                            && (row["untilMs"] == 0
                                || row["untilMs"].as_u64() > row["atMs"].as_u64()),
                        "invalid ban"
                    );
                    &row["id"]
                } else {
                    row.get("player").unwrap_or(row)
                };
                let current = key.as_str().context("invalid page key")?;
                ensure!(
                    previous.is_none_or(|prev| prev < current),
                    "unordered admission results"
                );
                previous = Some(current);
            }
        }
        _ => ensure!(
            n("generation")
                == request["generation"].as_u64().unwrap() + u64::from(b["changed"] == true),
            "invalid mutation generation"
        ),
    }
    Ok(())
}

pub fn exchange(
    stream: Box<dyn Stream>,
    instance: String,
    op: Operation,
    deadline: Instant,
) -> Result<Value> {
    let mut s = Session {
        stream,
        instance,
        id: 0,
        methods: vec![],
        deadline,
    };
    let mut hello = json!({"versions":[1],"framework":VERSION,"fingerprint":FINGERPRINT});
    if matches!(op, Operation::Admission { .. }) {
        hello["extensions"] = json!(["admission.1"]);
    }
    s.call("hello", hello)?;
    match op {
        Operation::Admission { method, body } => {
            if !admission_method(&method)
                || !["admission.capabilities", &method]
                    .iter()
                    .all(|m| s.methods.iter().any(|v| v == *m))
            {
                return Err(Rejection {
                    method: "admission.capabilities".into(),
                    code: "unsupported".into(),
                }
                .into());
            }
            ensure!(
                body.get("reason")
                    .is_none_or(|r| r.as_str().is_some_and(|v| !v.trim().is_empty())),
                "empty reason"
            );
            let result = s.call(&method, body.clone())?;
            admission_reply(&method, &body, &result, &s.methods)?;
            Ok(result)
        }
        Operation::Health => s.call("health", json!({})),
        Operation::Stats => s.call("stats", json!({})),
        Operation::Players => s.call("players.list", json!({})),
        Operation::Kick(player, connection) => s.call(
            "players.kick",
            json!({"player":player,"connection":connection}),
        ),
        Operation::Validate(sha) => s.call("config.validate", json!({"sha256":sha})),
        Operation::Status => s.call("status", json!({})),
        Operation::Readiness => s.call("readiness", json!({})),
        Operation::Logs(after) => s.call("logs.read", json!({"after":after})),
        Operation::Resources => Ok(json!({"resources":s.list()?})),
        Operation::Refresh => s.call("resources.manage", json!({"action":"refresh"})),
        Operation::Manage(action, id) => {
            ensure!(
                s.methods.iter().any(|m| m == "resources.manage"),
                "unsupported or unauthorized method resources.manage"
            );
            // Protocol resource identifiers are not local package filenames.
            let resource = schema::CONTROL["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .find_map(|rule| {
                    rule.pointer("/properties/body/properties/resources/items/properties/resource")
                })
                .context("missing control resource schema")?;
            schema::check(resource, &json!(id), "resource identifier")?;
            let list = s.list()?;
            let row = list
                .iter()
                .find(|r| r["resource"] == id)
                .ok_or_else(|| Rejection {
                    method: "resources.manage".into(),
                    code: "not_found".into(),
                })?;
            s.call(
                "resources.manage",
                json!({"action":action.name(),"resource":id,"generation":row["generation"]}),
            )
        }
        Operation::Shutdown => s.call("shutdown", json!({})),
        Operation::Restart => s.call("restart", json!({})),
    }
}

#[cfg(test)]
mod native_transcript {
    use super::*;
    use std::io::{Cursor, Read, Write};
    struct Pair {
        expected: Value,
        out: Vec<u8>,
        reply: Cursor<Vec<u8>>,
    }
    impl Read for Pair {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reply.read(buf)
        }
    }
    impl Write for Pair {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.out.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            let n = u32::from_le_bytes(self.out[..4].try_into().unwrap()) as usize;
            assert_eq!(n, self.out.len() - 4);
            let request = object(&self.out[4..]).unwrap();
            assert!((1..=30000).contains(&request["timeoutMs"].as_u64().unwrap()));
            self.expected["timeoutMs"] = request["timeoutMs"].clone();
            if request["method"] == "hello" {
                assert_ne!(self.expected["body"]["fingerprint"], FINGERPRINT);
                assert!(request["timeoutMs"].as_u64().unwrap() <= 10000);
                self.expected["body"]["fingerprint"] = json!(FINGERPRINT);
            }
            assert_eq!(request, self.expected);
            Ok(())
        }
    }
    #[test]
    fn replay_independent_08d_pairs() -> Result<()> {
        let raw = include_str!("../../tests/fixtures/history/control-native.jsonl");
        assert_eq!(
            crate::cache::digest(raw.as_bytes()),
            "5923c17e63563cd2408dc0a7c1d70f31b928b7961ea46be57cd0618bf235ad2d"
        );
        let mut seen = std::collections::BTreeSet::new();
        let mut methods = vec![];
        for line in raw.lines() {
            let pair = object(line.as_bytes())?;
            let q = &pair["request"];
            let r = &pair["response"];
            schema::check(&schema::CONTROL, q, "native request")?;
            let method = q["method"].as_str().unwrap();
            seen.insert(method.to_owned());
            let mut body = q["body"].clone();
            if method == "hello" {
                // Recorded hello is historical evidence only. Use the real current outgoing body.
                body = json!({"versions":[1],"framework":VERSION,"fingerprint":FINGERPRINT});
                methods = r["body"]["methods"].as_array().unwrap().clone();
            }
            let bytes = serde_json::to_vec(r)?;
            let reply = Cursor::new([&(bytes.len() as u32).to_le_bytes()[..], &bytes].concat());
            let mut session = Session {
                stream: Box::new(Pair {
                    expected: q.clone(),
                    out: vec![],
                    reply,
                }),
                instance: q["instance"].as_str().unwrap().into(),
                id: q["id"].as_u64().unwrap() - 1,
                methods: methods.clone(),
                deadline: Instant::now() + Duration::from_secs(30),
            };
            let answer = session.call(method, body);
            if r["kind"] == "error" {
                assert_eq!(
                    answer
                        .unwrap_err()
                        .downcast_ref::<Rejection>()
                        .unwrap()
                        .code,
                    r["code"]
                );
            } else {
                assert_eq!(answer?, r["body"]);
            }
        }
        assert_eq!((raw.lines().count(), seen.len()), (22, 13));
        Ok(())
    }
}
