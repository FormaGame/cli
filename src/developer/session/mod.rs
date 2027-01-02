//! Only a directly launched, attested standalone peer may own this stream.
#[cfg(test)]
mod tests;
#[cfg(windows)]
pub(crate) mod windows;
mod wire;
use super::sdk::manifest::{FINGERPRINT, VERSION};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
#[cfg(any(windows, test))]
use std::io::{Read, Write};
use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
pub static STOP: AtomicBool = AtomicBool::new(false);
pub const PROFILE: &str = "diagnostics.v2.1";
pub const SCHEMA: &str = "6fcc07d8f2fe2e3d369da3150b95b19f043105e7f1f1f47f4fefcafe45d7e50d";
#[cfg(any(windows, test))]
const HELLO_TIMEOUT_SECS: u64 = 90;
#[cfg(any(windows, test))]
const PENDING_SLACK_SECS: u64 = 10;
const RELOAD_TIMEOUT_SECS: u64 = 35;
pub struct Peer {
    name: String,
    version: u8,
    extra: bool,
    sent: u64,
    received: u64,
    input: mpsc::Receiver<Result<Vec<u8>>>,
    output: mpsc::SyncSender<Value>,
    last: Option<Instant>,
    active: bool,
    subscribed: bool,
    compatible: bool,
    resources: BTreeMap<String, (u64, String)>,
    staged: BTreeMap<String, String>,
    stopped: std::collections::BTreeSet<String>,
    #[cfg(windows)]
    process: Option<windows::Process>,
}
#[cfg(any(windows, test))]
fn random() -> Result<String> {
    use ring::rand::SecureRandom;
    let mut bytes = [0; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("session randomness unavailable"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
fn failure_guidance(code: &str) -> &'static str {
    match code {
        "incompatible" => "game contract differs; update Forma or the CLI",
        "wrong_experience" => "installed forma.lock changed; restart forma dev",
        "integrity" => "installed files differ from forma.lock; run forma repair",
        "not_found" => "game started without an experience or resource is missing",
        "cancelled" => "game exited before the developer session completed",
        "unsupported_version" => "game does not support the requested developer protocol version",
        "unauthorized" => "enable Developer Mode and approve the folder in Forma",
        "stale" => "resource generation or lockfile changed; re-inspect and retry",
        "busy" => "another reload is already in progress",
        "denied" => "developer access or capability grant was denied",
        "timeout" => "game operation timed out",
        "restart_required" => "resource graph changed; restart forma dev",
        _ => "inspect the game log for local details",
    }
}

#[cfg(any(windows, test))]
fn denied_guidance(reason: &str) -> &'static str {
    match reason {
        "consent" => "project approval was declined in Forma; run forma dev again to re-prompt",
        "disabled" => "Developer Mode is off; turn it on in Forma Privacy & safety settings",
        "operator" => "operator policy files are invalid; inspect the game log",
        _ => "native consent denied",
    }
}

fn revoked_guidance(reason: &str) -> &'static str {
    match reason {
        "disabled" => "Developer Mode was turned off in Forma",
        "folder" => "folder approval was revoked in Forma",
        "policy" => "operator policy changed in Forma",
        "grants" => "package capability grants changed in Forma",
        _ => "developer access was revoked by Forma",
    }
}

#[derive(Debug)]
pub struct Finished(pub &'static str);
impl std::fmt::Display for Finished {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Finished {}

fn classify_exit(code: Option<u32>, announced: bool) -> Result<()> {
    match (code, announced) {
        (Some(0), true) => Err(Finished("Game closed normally.").into()),
        (Some(0), false) => bail!("Game exited without a shutdown notification. Restart forma dev"),
        (Some(n), _) => bail!("Game exited unexpectedly (0x{n:08x}). Check the game crash log"),
        (None, true) => {
            bail!("Shutdown was announced but a normal game exit could not be verified")
        }
        (None, false) => bail!("Unexpected developer pipe closure. Restart forma dev"),
    }
}

fn local_location(message: &str, root: &std::path::Path) -> Option<String> {
    // Accept a leading relative Lua location only if the script exists in
    // this exact staged resource. Never copy arbitrary surrounding peer text.
    static LOCATION: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(?:[a-z_]{1,32}: )?((?:client|shared|server)/(?:[a-zA-Z0-9_-]+/)*[a-zA-Z0-9_-]+\.lua):([1-9][0-9]{0,8}):").unwrap()
    });
    let parts = LOCATION.captures(message)?;
    let name = parts.get(1)?.as_str();
    if name.len() > 192 {
        return None;
    }
    let mut path = root.to_owned();
    for component in name.split('/') {
        path.push(component);
        if !super::sdk::store::safe(&path).ok()? {
            return None;
        }
    }
    path.is_file().then(|| format!("{}:{}", name, &parts[2]))
}
fn safe_message(message: &str) -> &'static str {
    match message {
        "Ready" => "Ready",
        "Lua error" => "Lua error",
        "Dependency failed" => "Dependency failed",
        m if m.contains("attempt to index a nil value") => "Attempt to index a nil value.",
        m if m.contains("attempt to call a nil value") => "Attempt to call a nil value.",
        m if m.contains("syntax error") => "Lua syntax error.",
        m if m.contains("stack overflow") => "Lua stack overflow.",
        _ => "",
    }
}

/// Free-form peer text is private. Only show reviewed literals and structured locations.
fn diagnostic(body: &Value) {
    let code = body["code"]
        .as_str()
        .filter(|s| {
            matches!(
                *s,
                "dependency_failed"
                    | "callback_error"
                    | "error"
                    | "unsupported_version"
                    | "unauthorized"
                    | "invalid_request"
                    | "wrong_experience"
                    | "not_found"
                    | "incompatible"
                    | "integrity"
                    | "stale"
                    | "busy"
                    | "denied"
                    | "timeout"
                    | "cancelled"
                    | "already_committed"
                    | "reload_failed"
                    | "restart_required"
                    | "internal"
            )
        })
        .unwrap_or("diagnostic");
    let msg = safe_message(body["message"].as_str().unwrap_or_default());
    if !msg.is_empty() || body["stack"].is_array() {
        eprintln!("{code} {msg}");
    }
    if let Some(stack) = body["stack"].as_array() {
        for loc in stack {
            eprintln!("  {}:{}", loc["file"].as_str().unwrap_or("?"), loc["line"]);
        }
    }
}
impl Peer {
    #[cfg(any(windows, test))]
    fn connect(
        mut r: impl Read + Send + 'static,
        mut w: impl Write + Send + 'static,
        version: u8,
        extra: bool,
    ) -> Result<Self> {
        // 14 complete frames plus one in progress fit the one MiB input ceiling.
        let (tx, input) = mpsc::sync_channel(14);
        let (output, rx) = mpsc::sync_channel(1);
        thread::spawn(move || {
            loop {
                let data = wire::read(&mut r);
                let end = data.is_err();
                if tx.try_send(data).is_err() || end {
                    break;
                }
            }
        });
        thread::spawn(move || {
            while let Ok(v) = rx.recv() {
                if wire::write(&mut w, &v).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            name: random()?,
            version,
            extra,
            sent: 0,
            received: 0,
            input,
            output,
            last: None,
            active: false,
            subscribed: false,
            compatible: false,
            resources: BTreeMap::new(),
            staged: BTreeMap::new(),
            stopped: Default::default(),
            #[cfg(windows)]
            process: None,
        })
    }
    fn send(&mut self, method: &str, body: Value) -> Result<()> {
        if let Some(t) = self.last {
            thread::sleep(Duration::from_millis(32).saturating_sub(t.elapsed()));
        }
        self.last = Some(Instant::now());
        self.sent += 1;
        let mut frame = json!({"v":self.version,"session":self.name,"method":method,"body":body});
        if self.version == 1 {
            frame["kind"] = json!("request");
            frame["id"] = json!(self.sent);
        } else {
            frame["seq"] = json!(self.sent);
        }
        let size = serde_json::to_vec(&frame)?.len();
        wire::validate(&frame, self.version, self.extra, size)?;
        self.output
            .try_send(frame)
            .map_err(|_| anyhow::anyhow!("developer writer closed or blocked"))
    }
    fn parse(&mut self, bytes: Vec<u8>) -> Result<Value> {
        let frame = wire::decode(&bytes)?;
        wire::validate(&frame, self.version, self.extra, bytes.len())?;
        ensure!(frame["session"] == self.name, "developer session mismatch");
        if self.version == 2 || frame["kind"] == "event" {
            self.received += 1;
            ensure!(
                frame["seq"] == self.received,
                "replayed or missing developer frame"
            );
        } else {
            ensure!(
                frame["id"] == self.sent
                    && matches!(frame["kind"].as_str(), Some("result" | "error")),
                "unsolicited developer reply"
            );
        }
        Ok(frame)
    }
    fn exit_code(&self, _wait: u32) -> Result<Option<u32>> {
        #[cfg(windows)]
        if let Some(p) = &self.process {
            return p.exit_code(_wait);
        }
        Ok(None)
    }
    fn inbound(&self, data: Result<Vec<u8>>) -> Result<Vec<u8>> {
        match data {
            Ok(bytes) => Ok(bytes),
            Err(err) if err.to_string() == "developer session disconnected" => {
                classify_exit(self.exit_code(300)?, false)?;
                Err(err)
            }
            Err(err) => Err(err),
        }
    }
    fn event(&mut self, f: &Value) -> Result<()> {
        let method = f["method"].as_str().unwrap();
        let b = &f["body"];
        // The reviewed Shipping peer reports menu exit as cancelled. Never
        // translate a cancellation alone, EOF alone or a crash to success.
        if self.active
            && ((self.version == 2
                && method == "session.failure"
                && b["code"] == "cancelled"
                && b["message"] == "The game ends.")
                || (self.version == 1 && method == "session.closed" && b["reason"] == "exit"))
        {
            let status = self.exit_code(10000)?;
            if let Ok(next) = self.input.try_recv() {
                ensure!(
                    next.is_err_and(|e| e.to_string() == "developer session disconnected"),
                    "unexpected data after game shutdown"
                );
            }
            return classify_exit(status, true);
        }
        match method {
            "session.failure" | "experience.failed" | "session.rejected" => {
                diagnostic(b);
                let code = b["code"].as_str().unwrap_or("internal");
                bail!(
                    "developer session failed during {method} ({code}): {}",
                    failure_guidance(code)
                )
            }
            "session.revoked" | "session.closed" => {
                let reason = b["reason"].as_str().unwrap_or("unknown");
                bail!(
                    "developer access closed ({reason}): {}",
                    revoked_guidance(reason)
                )
            }
            _ => ensure!(self.active, "unexpected frame before session ready"),
        }
        ensure!(
            self.version == 2 || f["kind"] == "event",
            "unexpected response"
        );
        match method {
            "runtime.compatibility" => {
                ensure!(
                    b["contract"] == VERSION && b["runtime"] == VERSION,
                    "runtime contract mismatch"
                );
                if self.version == 2 {
                    ensure!(
                        self.subscribed
                            && !self.compatible
                            && b["fingerprint"] == FINGERPRINT
                            && b["role"] == "standalone",
                        "unapproved diagnostic profile or role"
                    );
                }
                self.compatible = true;
            }
            "resource.started" | "resource.stopped" | "resource.reloaded" | "resource.log"
            | "resource.error" | "resource.failed" => {
                if self.version == 2 {
                    ensure!(
                        self.subscribed
                            && self.compatible
                            && matches!(
                                method,
                                "resource.started"
                                    | "resource.stopped"
                                    | "resource.log"
                                    | "resource.error"
                            ),
                        "unexpected feedback"
                    );
                }
                let id = b["resource"].as_str().context("missing event resource")?;
                if self.version == 2 {
                    ensure!(
                        self.resources.keys().take(32).any(|r| r == id),
                        "resource outside subscription"
                    );
                    if let Some(dep) = b["dependency"].as_str() {
                        ensure!(
                            dep == "none" || self.resources.contains_key(dep),
                            "unknown diagnostic dependency"
                        );
                    }
                }
                let (generation, checksum) = self
                    .resources
                    .get_mut(id)
                    .context("resource outside approved experience")?;
                let g = b["generation"].as_u64().unwrap_or(0);
                if self.version == 2 {
                    ensure!(g >= *generation, "retired resource generation");
                    if method == "resource.log" {
                        ensure!(
                            g == *generation && g > 0 && !self.stopped.contains(id),
                            "unexpected log generation"
                        );
                    }
                    if method == "resource.error" {
                        let dep = b["dependency"].as_str().unwrap();
                        ensure!(
                            if b["code"] == "dependency_failed" {
                                dep != "none" && crate::package_id(dep).is_ok()
                            } else {
                                dep == "none"
                                    && b["stack"].as_array().is_some_and(|a| !a.is_empty())
                            },
                            "invalid diagnostic scope"
                        );
                    }
                }
                if method == "resource.stopped" {
                    ensure!(
                        g == *generation && self.stopped.insert(id.into()),
                        "unexpected stopped generation"
                    );
                }
                if matches!(method, "resource.started" | "resource.reloaded") {
                    ensure!(
                        (b["checksum"] == *self.staged.get(id).unwrap_or(checksum)
                            || (method == "resource.started"
                                && self.stopped.contains(id)
                                && b["checksum"] == *checksum))
                            && g >= *generation
                            && (!self.stopped.contains(id) || g > *generation),
                        "resource event and installed lock differ"
                    );
                    self.stopped.remove(id);
                    *generation = g;
                }
                if matches!(
                    method,
                    "resource.log" | "resource.error" | "resource.failed"
                ) {
                    if method != "resource.log" {
                        eprintln!("[{id} generation {g}] {method}");
                    }
                    diagnostic(b);
                }
            }
            "world.ready" | "player.ready" | "experience.loaded" if self.version == 1 => {}
            _ => bail!("unexpected developer session transition"),
        }
        Ok(())
    }
    fn wait(&mut self, request: &str, methods: &[&str], seconds: u64) -> Result<Value> {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        loop {
            if STOP.load(Ordering::Relaxed) && request != "session.stop" {
                if let Some(code) = self.exit_code(0)? {
                    classify_exit(Some(code), false)?;
                }
                return Err(Finished("Developer session interrupted.").into());
            }
            if Instant::now() >= deadline {
                if request == "resource.reload" && self.version == 1 {
                    self.send("session.cancel", json!({"request":self.sent}))?;
                }
                bail!(
                    "{request} timed out. Outcome unknown. Inspect the client and restart forma dev"
                );
            }
            let bytes = match self.input.recv_timeout(Duration::from_millis(30)) {
                Ok(b) => self.inbound(b)?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => bail!("developer session disconnected or overloaded"),
            };
            let frame = self.parse(bytes)?;
            let m = frame["method"].as_str().unwrap();
            if self.version == 1 && frame["kind"] != "event" {
                ensure!(request == m, "wrong response method");
                if frame["kind"] == "error" {
                    if request == "resource.reload" {
                        return Err(Rejected(format!(
                            "reload refused ({})",
                            frame["body"]["code"]
                        ))
                        .into());
                    }
                    diagnostic(&frame["body"]);
                    bail!(
                        "{request} rejected ({}). Check Developer Mode, folder approval and lock, then start a fresh session",
                        frame["body"]["code"]
                    )
                }
                return Ok(frame["body"].clone());
            }
            if methods.contains(&m)
                && (self.version == 2 || matches!(m, "session.ready" | "session.closed"))
            {
                return Ok(frame);
            }
            ensure!(
                request != "session.stop"
                    || matches!(m, "session.revoked" | "session.failure" | "session.closed"),
                "unexpected frame during shutdown"
            );
            self.event(&frame)?;
        }
    }
    pub fn idle(&mut self) -> Result<()> {
        loop {
            match self.input.try_recv() {
                Ok(bytes) => {
                    let f = self.parse(self.inbound(bytes)?)?;
                    self.event(&f)?;
                }
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(_) => bail!("developer session disconnected. Restart forma dev"),
            }
        }
    }
    pub(super) fn inspect(&mut self, id: &str) -> Result<u64> {
        self.send("resource.inspect", json!({"resource":id}))?;
        let f = self.wait(
            "resource.inspect",
            &["resource.inspected", "resource.failed"],
            5,
        )?;
        let (summary, checksum) = if self.version == 1 {
            ensure!(
                f["summary"]["state"] == "running",
                "{id} is not running ({})",
                f["summary"]["state"]
            );
            (&f["summary"], &f["checksum"])
        } else {
            if f["method"] == "resource.failed" {
                diagnostic(&f["body"]);
                bail!("{id} inspection failed ({})", f["body"]["code"]);
            }
            (&f["body"], &f["body"]["checksum"])
        };
        let (generation, expected) = self.resources.get_mut(id).context("unknown resource")?;
        let g = summary["generation"]
            .as_u64()
            .context("missing generation")?;
        ensure!(
            summary["resource"] == id
                && !self.stopped.contains(id)
                && checksum == expected
                && g >= *generation
                && g > 0,
            "{id} stale generation or checksum. Restart forma dev"
        );
        *generation = g;
        Ok(g)
    }
    #[cfg(any(windows, test))]
    pub fn start(&mut self, lock: &str, resources: BTreeMap<String, String>) -> Result<()> {
        ensure!(!resources.is_empty(), "no resources to inspect");
        let ids: Vec<_> = resources.keys().cloned().collect();
        self.resources = resources.into_iter().map(|(id, s)| (id, (0, s))).collect();
        self.send("session.hello",json!({"versions":if self.version==2{vec![2,1]}else{vec![1]},"contract":VERSION,"lock":lock}))?;
        let terminal = ["session.ready", "session.denied", "session.timeout"];
        if self.version == 2 {
            let mut f = self.wait(
                "session.hello",
                &["session.ready", "session.pending", "session.denied"],
                HELLO_TIMEOUT_SECS,
            )?;
            if f["method"] == "session.pending" {
                eprintln!("Pending native consent. Review the requested packages in Forma.");
                let mut seen = std::collections::BTreeSet::new();
                for p in f["body"]["packages"].as_array().unwrap() {
                    let id = p["resource"].as_str().unwrap();
                    ensure!(
                        self.resources.contains_key(id) && seen.insert(id),
                        "unexpected consent resource"
                    );
                    eprintln!("{id} requests {}", p["capabilities"]);
                }
                ensure!(seen.len() == ids.len(), "incomplete consent resource list");
                let deadline_secs =
                    f["body"]["deadlineMs"].as_u64().unwrap_or(120_000) / 1000 + PENDING_SLACK_SECS;
                f = self.wait("session.hello", &terminal, deadline_secs)?;
            }
            if f["method"] == "session.denied" {
                let reason = f["body"]["reason"].as_str().unwrap_or("consent");
                bail!(
                    "native consent denied ({reason}): {}",
                    denied_guidance(reason)
                );
            }
            if f["method"] == "session.timeout" {
                let after = f["body"]["afterMs"].as_u64().unwrap_or(120_000) / 1000;
                bail!("native consent timed out after {after}s: nobody answered in Forma");
            }
            ensure!(
                f["method"] == "session.ready",
                "native consent denied or expired ({})",
                f["body"]
            );
            ensure!(
                f["body"]["contract"] == VERSION && f["body"]["lock"] == lock,
                "native contract or forma.lock mismatch"
            );
        } else {
            let hello = self.wait("session.hello", &[], HELLO_TIMEOUT_SECS)?;
            ensure!(
                hello["selected"] == 1 && hello["runtime"] == VERSION,
                "incompatible prior peer"
            );
            self.wait("session.ready", &["session.ready"], 5)?;
        }
        println!("Runtime connected. Checking loaded experience against forma.lock…");
        self.active = true;
        if self.version == 1 || self.extra {
            self.send(
                "logs.subscribe",
                json!({"minimum":"info","resources":ids.iter().take(32).collect::<Vec<_>>()}),
            )?;
            let f = self.wait("logs.subscribe", &["logs.subscribe"], 5)?;
            self.subscribed = if self.version == 1 {
                f["accepted"] == true
            } else {
                f["body"]["accepted"] == true
            };
            ensure!(self.subscribed, "runtime declined diagnostics");
        }
        for id in &ids {
            let generation = self.inspect(id)?;
            println!("Active resource {id} · generation {generation}");
        }
        if self.extra || self.version == 1 {
            ensure!(self.compatible, "missing runtime compatibility event");
        }
        println!(
            "Verified {} active resource generations against forma.lock",
            ids.len()
        );
        Ok(())
    }
    pub fn reload(
        &mut self,
        id: &str,
        changes: BTreeMap<String, String>,
        lock: &str,
    ) -> Result<()> {
        let checksum = changes.get(id).context("missing new checksum")?.clone();
        self.idle()?;
        let started = Instant::now();
        let previous = self.inspect(id)?;
        self.staged = changes;
        self.send(
            "resource.reload",
            json!({"resource":id,"generation":previous,"checksum":checksum,"lock":lock}),
        )?;
        let response = self.wait(
            "resource.reload",
            &["resource.reloaded", "resource.failed"],
            RELOAD_TIMEOUT_SECS,
        );
        let staged = std::mem::take(&mut self.staged);
        let f = response?;
        if f["method"] == "resource.failed" {
            let b = &f["body"];
            let code = b["code"].as_str().unwrap_or("internal");
            if let Some(loc) = local_location(
                b["message"].as_str().unwrap_or_default(),
                &std::path::Path::new("resources").join(id),
            ) {
                eprintln!("[{id}] {loc}");
            }
            let hint = if code == "reload_failed" {
                "Correct the script and save again."
            } else {
                failure_guidance(code)
            };
            return Err(Rejected(format!("[{id}] Reload failed ({code}, previous generation {previous}). {} {hint} In Forma use /dev resources errors {id}",safe_message(b["message"].as_str().unwrap_or_default()))).into());
        }
        let b = if self.version == 1 { &f } else { &f["body"] };
        let g = b["generation"]
            .as_u64()
            .context("missing reload generation")?;
        ensure!(
            b["resource"] == id && b["checksum"] == checksum && g > previous,
            "invalid reload acknowledgement"
        );
        for (name, sum) in staged {
            self.resources
                .get_mut(&name)
                .context("unknown changed resource")?
                .1 = sum;
        }
        self.resources.insert(id.into(), (g, checksum));
        println!(
            "[{id}] Reloaded in {} ms · generation {g}",
            started.elapsed().as_millis()
        );
        Ok(())
    }
    pub fn stop(&mut self) -> Result<()> {
        self.send("session.stop", json!({}))?;
        let f = self.wait("session.stop", &["session.stopped"], 5)?;
        if self.version == 1 {
            ensure!(f["accepted"] == true, "stop refused");
            self.wait("session.stop", &["session.closed"], 5)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
pub(super) use windows::launch;

#[derive(Debug)]
pub struct Rejected(String);
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Rejected {}
