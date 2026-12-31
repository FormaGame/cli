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
        write!(
            f,
            "server rejected {} ({}). Check status and permissions before retrying",
            self.method, self.code
        )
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
            .min(30000) as u64;
        ensure!(
            timeout > 0,
            "control deadline reached. Re-query before retrying"
        );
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
        ensure!(
            Instant::now() < until && Instant::now() < self.deadline,
            "late result. Re-query state"
        );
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
    s.call(
        "hello",
        json!({"versions":[1],"framework":VERSION,"fingerprint":FINGERPRINT}),
    )?;
    match op {
        Operation::Status => s.call("status", json!({})),
        Operation::Readiness => s.call("readiness", json!({})),
        Operation::Logs(after) => s.call("logs.read", json!({"after":after})),
        Operation::Resources => Ok(json!({"resources":s.list()?})),
        Operation::Refresh => s.call("resources.manage", json!({"action":"refresh"})),
        Operation::Manage(action, id) => {
            let list = s.list()?;
            let row = list
                .iter()
                .find(|r| r["resource"] == id)
                .context("unknown resource. Run forma server resources list")?;
            s.call(
                "resources.manage",
                json!({"action":action.name(),"resource":id,"generation":row["generation"]}),
            )
        }
        Operation::Shutdown => s.call("shutdown", json!({})),
        Operation::Restart => s.call("restart", json!({})),
    }
}
