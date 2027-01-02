use super::*;
use std::{
    net::UdpSocket,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
};

// Only retry short-lived Windows metadata conflicts. Never replay a native
// request. Each attempt revalidates the destination and atomically persists
// a fully synced sibling file. The previous record survives failed attempts.
fn metadata_retry<T>(
    windows: bool,
    until: Instant,
    mut op: impl FnMut() -> Result<T>,
) -> Result<T> {
    let until = until.min(Instant::now() + Duration::from_secs(2));
    let mut delay = Duration::from_millis(10);
    loop {
        match op() {
            Err(e)
                if windows
                    && matches!(
                        e.downcast_ref::<std::io::Error>()
                            .and_then(|e| e.raw_os_error()),
                        Some(5 | 32 | 33)
                    ) =>
            {
                if Instant::now() + delay >= until {
                    return Err(e.context("Windows metadata retry budget exhausted"));
                }
                thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_millis(125));
            }
            other => return other,
        }
    }
}
fn publish(path: &Path, v: &impl serde::Serialize, until: Instant) -> Result<()> {
    let bytes = serde_json::to_vec(v)?;
    metadata_retry(cfg!(windows), until, || store::atomic(path, &bytes))
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    pid: u32,
    birth: u64,
    digest: String,
    instance: Option<String>,
    grace: u64,
    config: String,
    draining: bool,
    restart: bool,
    ready: bool,
}
impl Record {
    fn write(&self, p: &Profile, until: Instant) -> Result<()> {
        publish(&p.record(), self, until)
    }
    fn exit_identity(&self) -> Value {
        json!({"pid":self.pid,"birth":self.birth,"instance":self.instance,"digest":self.digest})
    }
    fn alive(&self, i: &Installation) -> Result<bool> {
        ensure!(
            self.pid > 0 && self.digest == i.digest,
            "invalid supervisor identity"
        );
        let Some(start) = platform::birth(self.pid, &i.executable)? else {
            return Ok(false);
        };
        ensure!(
            start == self.birth,
            "stale process creation identity. Refusing PID reuse"
        );
        Ok(true)
    }
}
impl Profile {
    fn runtime(&self) -> PathBuf {
        self.root.join("runtime")
    }
    fn record(&self) -> PathBuf {
        self.runtime().join(".supervisor.json")
    }
    fn discovery(&self) -> PathBuf {
        self.runtime().join(format!("{}.json", self.name))
    }
    fn read_record(&self, until: Instant) -> Result<Option<Record>> {
        metadata_retry(cfg!(windows), until, || {
            // Preflight and restart observers may race atomic replacement.
            // Check and read one opened generation, never re-resolve the path.
            use std::io::Read;
            let path = self.record();
            if !store::safe(&path)? {
                return Ok(None);
            }
            let mut options = File::options();
            options.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.custom_flags(
                    windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT,
                );
            }
            let file = match options.open(path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            };
            let meta = file.metadata()?;
            ensure!(
                meta.is_file() && meta.len() <= 4096,
                "expected bounded supervisor record"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if meta.nlink() == 0 {
                    return Ok(None);
                }
                ensure!(meta.nlink() == 1, "linked supervisor record");
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    meta.file_attributes() & 0x400 == 0,
                    "reparse supervisor record"
                );
                single_link(&file)?;
            }
            let mut raw = Vec::new();
            file.take(4097).read_to_end(&mut raw)?;
            ensure!(raw.len() <= 4096, "oversize supervisor record");
            let r: Record = serde_json::from_slice(&raw)
                .context("damaged supervisor record. Verify server exit before manual recovery")?;
            schema::check(
                &schema::SERVER["properties"]["shutdown"]["properties"]["graceSeconds"],
                &json!(r.grace),
                "record grace",
            )?;
            Ok(Some(r))
        })
        .context("read supervisor record")
    }
    fn discover(&self, r: &Record, i: &Installation) -> Result<Value> {
        let d = self.discovery_data()?;
        ensure!(
            d["profile"] == self.name
                && d["pid"] == r.pid
                && d["fingerprint"] == FINGERPRINT
                && d["buildId"] == i.build
                && d["protocols"].as_array().unwrap().contains(&json!(1))
                && r.instance.as_ref().is_none_or(|id| d["instance"] == *id),
            "stale or incompatible discovery. Verify the 08D build, profile and instance"
        );
        Ok(d)
    }
    fn query(
        &self,
        r: &Record,
        i: &Installation,
        op: Operation,
        until: Instant,
    ) -> Result<(String, Value)> {
        ensure!(r.alive(i)?, Failure::Unavailable);
        let d = self.discover(r, i)?;
        let instance = d["instance"].as_str().unwrap().to_owned();
        let token = d["endpoint"].as_str().unwrap().to_owned();
        let runtime = self.runtime();
        let pid = r.pid;
        let birth = r.birth;
        let exe = i.executable.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let deadline = until.min(Instant::now() + Duration::from_secs(30));
        let worker = thread::Builder::new().spawn(move || {
            let result = (|| {
                let stream =
                    platform::connect(&runtime, &token, pid).context(Failure::Unavailable)?;
                ensure!(
                    platform::birth(pid, &exe)? == Some(birth),
                    "server process changed during connection"
                );
                let value =
                    control::exchange(stream, instance.clone(), op, deadline).map_err(|e| {
                        if e.is::<Rejection>() || e.is::<Failure>() {
                            e
                        } else if Instant::now() >= deadline {
                            e.context(Failure::Timeout)
                        } else if e.is::<std::io::Error>() {
                            e.context(Failure::Unavailable)
                        } else {
                            e.context(Failure::InvalidResponse)
                        }
                    })?;
                Ok((instance, value))
            })();
            let _ = tx.send(result);
        })?;
        let answer = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        #[cfg(windows)]
        if answer.is_err() {
            use std::os::windows::io::AsRawHandle;
            // Cancel only the pending synchronous pipe I/O on this worker.
            unsafe {
                windows_sys::Win32::System::IO::CancelSynchronousIo(worker.as_raw_handle());
            }
        }
        drop(worker);
        answer
            .context(Failure::Timeout)
            .context("management reply missing. Re-query status before retrying any change")?
    }
    // Called only after an authenticated shutdown and observed process exit.
    // Re-enter in launch/editor order. A newer owner takes over reconciliation.
    fn retire_orphan(
        &self,
        stopped: &Record,
        image: &Installation,
        budget: Budget<'_>,
    ) -> Result<()> {
        budget.check()?;
        let _owner = coordination::attempt(&self.runtime().join("supervisor.lock"))?
            .context(Failure::Busy)?;
        let _control = control_lock(&self.runtime(), budget)?;
        let Some(current) = self.read_record(budget.end)? else {
            return Ok(());
        };
        ensure!(
            current.draining
                && !current.restart
                && current.exit_identity() == stopped.exit_identity()
                && current.config == stopped.config,
            Failure::InstanceReplaced
        );
        ensure!(!leased(self)?, Failure::InstanceReplaced);
        self.clean(&current, image)
    }
    fn clean(&self, r: &Record, i: &Installation) -> Result<()> {
        ensure!(!r.alive(i)?, "server still running");
        if store::safe(&self.discovery())? {
            ensure!(
                r.instance.is_some(),
                "unconfirmed discovery. Verify server exit and move stale record aside"
            );
            self.discover(r, i)?;
            ensure!(!leased(self)?, Failure::InstanceReplaced);
            fs::remove_file(self.discovery())?;
        }
        metadata_retry(
            cfg!(windows),
            Instant::now() + Duration::from_secs(2),
            || Ok(fs::remove_file(self.record())?),
        )
        .context("retire supervisor record")?;
        Ok(())
    }
}
const POLL: Duration = Duration::from_millis(100);
/// One log stream. Drop on retirement to release the verified executable.
/// Each page still negotiates a fresh authenticated connection under control.guard.
pub struct LogReader<'a> {
    manager: &'a Manager,
    profile: &'a Profile,
    image: Option<install::VerifiedImage>,
    instance: Option<String>,
}
impl LogReader<'_> {
    pub fn page(
        &mut self,
        after: u64,
        deadline: Instant,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let page = self.manager.dispatch(
            self.profile,
            Operation::Logs(after),
            true,
            Budget {
                end: deadline,
                cancel,
            },
            self.instance.as_deref(),
            Some(&mut self.image),
        )?;
        self.instance = Some(
            page["instance"]
                .as_str()
                .context("missing log instance")?
                .to_owned(),
        );
        Ok(page)
    }
}
impl Manager {
    pub fn log_reader<'a>(
        &'a self,
        profile: &'a Profile,
        instance: Option<String>,
    ) -> LogReader<'a> {
        LogReader {
            manager: self,
            profile,
            instance,
            image: None,
        }
    }

    /// Bind admission pages and mutations to the observed instance before
    /// sending any bytes. Discovery/status return the local instance token.
    pub fn admission(
        &self,
        p: &Profile,
        instance: Option<&str>,
        method: &str,
        body: Value,
        deadline: Instant,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Value> {
        ensure!(
            instance.is_some() || matches!(method, "admission.capabilities" | "admission.status"),
            "discover admission instance first"
        );
        self.dispatch(
            p,
            Operation::Admission {
                method: method.into(),
                body,
            },
            true,
            Budget {
                end: deadline,
                cancel,
            },
            instance,
            None,
        )
    }

    /// A new authenticated connection per operation. Never retries a mutation.
    pub fn request(&self, p: &Profile, op: Operation) -> Result<Value> {
        self.request_until(p, op, Instant::now() + Duration::from_secs(4000), &|| false)
    }
    /// Cancellation before dispatch prevents a command. Once acknowledged,
    /// intent publication is completed even if the caller stops observing.
    pub fn request_until(
        &self,
        p: &Profile,
        op: Operation,
        deadline: Instant,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Value> {
        self.dispatch(
            p,
            op,
            true,
            Budget {
                end: deadline,
                cancel,
            },
            None,
            None,
        )
    }
    /// Binds an existing cursor to its instance *before* sending logs.read.
    pub fn log_page(
        &self,
        p: &Profile,
        after: u64,
        instance: Option<&str>,
        deadline: Instant,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Value> {
        self.dispatch(
            p,
            Operation::Logs(after),
            true,
            Budget {
                end: deadline,
                cancel,
            },
            instance,
            None,
        )
    }
    fn drain_local(&self, p: &Profile, restart: bool) -> Result<()> {
        self.dispatch(
            p,
            if restart {
                Operation::Restart
            } else {
                Operation::Shutdown
            },
            false,
            Budget {
                end: Instant::now() + Duration::from_secs(4000),
                cancel: &|| false,
            },
            None,
            None,
        )?;
        Ok(())
    }
    fn dispatch(
        &self,
        p: &Profile,
        op: Operation,
        wait_restart: bool,
        budget: Budget<'_>,
        expected: Option<&str>,
        cache: Option<&mut Option<install::VerifiedImage>>,
    ) -> Result<Value> {
        budget.check()?;
        dir(&p.runtime())?;
        let deadline = budget.end.min(Instant::now() + Duration::from_secs(30));
        let reading = cache.is_some();
        let preflight = cfg!(windows) || reading;
        let mut temporary = None;
        let prepared = cache.unwrap_or(&mut temporary);
        if preflight
            && let Some(r) = p.read_record(deadline)?
            && r.ready
            && !r.draining
            && expected.is_none_or(|id| Some(id) == r.instance.as_deref())
            && prepared.as_ref().is_none_or(|held| held.digest != r.digest)
        {
            *prepared = Some(self.prepare_image(&r.digest)?);
        }
        let _lock = control_lock(
            &p.runtime(),
            Budget {
                end: deadline,
                ..budget
            },
        )?;
        let status = matches!(op, Operation::Status);
        let record = p.read_record(deadline)?;
        let owned = supervised(p)?;
        if let Some(previous) = expected
            && let Some(r) = &record
            && let Some(current) = &r.instance
            && previous != current
        {
            return Err(anyhow::Error::new(Failure::InstanceReplaced)
                .context("server restarted. Run logs again with a fresh cursor"));
        }
        // The native process may retire discovery as soon as it acknowledges
        // drain. Never open it between that acknowledgement and the next ready record.
        if owned && record.as_ref().is_some_and(|r| r.draining) {
            bail!(Failure::Busy)
        }
        if owned && record.as_ref().is_none_or(|r| !r.ready) {
            if status {
                return Ok(json!({"supervisor":"initializing"}));
            }
            return Err(
                anyhow::Error::new(Failure::Busy).context("waiting for authenticated readiness")
            );
        }
        let image = |id: &str, held: Option<&install::VerifiedImage>| -> Result<Installation> {
            if let Some(held) = held
                && held.digest == id
            {
                return self.recheck_image(held);
            }
            self.running_image(id)
        };
        let tracked = record.as_ref().map(|r| (r.pid, r.birth));
        let mut r = match record {
            Some(old)
                if !owned
                    && leased(p)?
                    && !old.alive(&image(&old.digest, prepared.as_ref())?)? =>
            {
                self.direct(p, prepared.as_ref())?
            }
            Some(old) => old,
            None if leased(p)? => self.direct(p, prepared.as_ref())?,
            None if status => {
                return Ok(
                    json!({"supervisor":if store::safe(&p.discovery())?{"stale"}else{"inactive"}}),
                );
            }
            None => {
                return Err(anyhow::Error::new(Failure::Unavailable)
                    .context("no live instance. Run forma server start"));
            }
        };
        // Direct starts have no supervisor preflight. Pin their image only
        // after full installation and profile verification on first attach.
        if reading && prepared.as_ref().is_none_or(|held| held.digest != r.digest) {
            *prepared = Some(self.prepare_image(&r.digest)?);
        }
        let i = image(&r.digest, prepared.as_ref())?;
        if !r.alive(&i)? {
            if !status {
                return Err(anyhow::Error::new(Failure::Unavailable)
                    .context("server exited. Check logs before restarting"));
            }
            return Ok(json!({"supervisor":"stale"}));
        }
        if !owned && !r.ready && leased(p)? {
            let d = p.discover(&r, &i)?;
            r.instance = Some(d["instance"].as_str().unwrap().into());
            r.ready = true;
        }
        if !r.ready || r.instance.is_none() {
            return Err(anyhow::Error::new(Failure::Unavailable)
                .context("waiting for authenticated readiness. Retry after startup"));
        }
        let restart = matches!(op, Operation::Restart);
        if restart && !owned {
            return Err(anyhow::Error::new(Failure::Unavailable).context("restart requires a live supervisor. Stop this direct or orphaned instance, then use forma server start"));
        }
        if !leased(p)? {
            return Err(anyhow::Error::new(Failure::Unavailable)
                .context("native lease missing. Refusing control"));
        }
        let stop = matches!(op, Operation::Shutdown | Operation::Restart);
        if r.draining {
            return Err(anyhow::Error::new(Failure::Busy).context("draining. Wait for exit"));
        }
        if expected.is_some() && expected != r.instance.as_deref() {
            bail!(Failure::InstanceReplaced)
        }
        Budget {
            end: deadline,
            ..budget
        }
        .check()?;
        if matches!(op, Operation::Admission { .. }) {
            ensure!(
                expected.is_some()
                    || matches!(&op,Operation::Admission{method,..} if matches!(method.as_str(),"admission.capabilities"|"admission.status")),
                "bind a current instance with Manager::admission"
            );
        }
        let log_page = matches!(op, Operation::Logs(_) | Operation::Admission { .. });
        let mutation = matches!(
            op,
            Operation::Manage(..) | Operation::Refresh | Operation::Kick(..)
        ) || stop;
        let (instance, mut reply) = match p.query(&r, &i, op, deadline) {
            Ok(pair) => pair,
            Err(e)
                if e.downcast_ref::<Rejection>()
                    .is_some_and(|r| r.code == "not_found") =>
            {
                return Err(e);
            }
            Err(e) if mutation => {
                let until = budget.end.min(Instant::now() + Duration::from_secs(10));
                let state = p.query(&r, &i, Operation::Status, until).ok().map(|v| v.1);
                let generations = p
                    .query(&r, &i, Operation::Resources, until)
                    .ok()
                    .map(|v| v.1);
                return Err(e.context(format!("No automatic retry. Review fresh status {} and generations {} before issuing another command",state.unwrap_or(Value::Null),generations.unwrap_or(Value::Null))));
            }
            Err(e) => return Err(e),
        };
        if log_page {
            reply["instance"] = json!(instance);
        }
        if stop {
            r.draining = true;
            r.restart = restart;
            if tracked == Some((r.pid, r.birth)) {
                r.write(p, budget.end)
                    .context("record acknowledged drain intent")
                    .context(Failure::Shutdown)?;
            }
            drop(_lock);
            drop(temporary);
            let deadline = Instant::now() + Duration::from_secs(r.grace.max(10));
            while r.alive(&i)?
                || (leased(p)?
                    && p.read_record(budget.end)?
                        .is_none_or(|v| v.instance == r.instance))
            {
                if Instant::now() >= deadline {
                    return Err(anyhow::Error::new(Failure::Timeout).context("grace expired after drain acknowledgement. Inspect the server. No forced termination attempted"));
                }
                budget.pause(POLL)?;
            }
            if !owned && tracked == Some((r.pid, r.birth)) {
                p.retire_orphan(&r, &i, budget)?;
            }
            reply["supervisor"] = json!("process_exited");
            if owned && wait_restart {
                // Only the supervisor can observe the child exit code. Never infer
                // clean shutdown from a disappearing pipe or a released lease.
                let ack = p.runtime().join(".clean-exit.json");
                let until = budget.end.min(Instant::now() + Duration::from_secs(10));
                loop {
                    budget.check()?;
                    if metadata_retry(cfg!(windows), until, || {
                        Ok(store::safe(&ack)? && object(&data(&ack, 4096)?)? == r.exit_identity())
                    })? {
                        break;
                    }
                    if Instant::now() >= until {
                        return Err(p.lifecycle_error(&r, Failure::Shutdown));
                    }
                    budget.pause(POLL)?;
                }
            }
            if restart && wait_restart {
                let until = budget.end.min(Instant::now() + Duration::from_secs(120));
                while Instant::now() < until {
                    budget.check()?;
                    if let Some(next) = p.read_record(until)?
                        && next.ready
                        && next.instance != r.instance
                    {
                        let _confirm = control_lock(
                            &p.runtime(),
                            Budget {
                                end: until,
                                ..budget
                            },
                        )?;
                        ensure!(
                            supervised(p)?
                                && leased(p)?
                                && p.read_record(until)?.is_some_and(|v| v.ready
                                    && !v.draining
                                    && v.exit_identity() == next.exit_identity()),
                            Failure::InstanceReplaced
                        );
                        let fresh = self.running_image(&next.digest)?;
                        budget.check()?;
                        let (_, confirmed) = p.query(&next, &fresh, Operation::Readiness, until)?;
                        ensure!(confirmed["ready"] == true, "replacement is not ready");
                        return Ok(confirmed);
                    }
                    if !supervised(p)? {
                        return Err(p.lifecycle_error(&r, Failure::Startup));
                    }
                    budget.pause(POLL)?;
                }
                return Err(anyhow::Error::new(Failure::Timeout)
                    .context("replacement startup timed out. Inspect status before retrying"));
            }
        }
        Ok(reply)
    }
    /// Run in the foreground. The callback receives supervisor events and
    /// schema-validated native readiness, never arbitrary child stdout.
    pub fn supervise(
        &self,
        p: &Profile,
        timeout: Duration,
        cancel: &dyn Fn() -> bool,
        emit: &mut dyn FnMut(Value),
    ) -> Result<()> {
        dir(&p.runtime())?;
        ensure!(
            (1..=3600).contains(&timeout.as_secs()),
            "choose a startup timeout of 1 to 3600 seconds"
        );
        let _supervisor = guard(&p.runtime().join("supervisor.lock")).map_err(|error| {
            if matches!(
                error.downcast_ref::<fs::TryLockError>(),
                Some(fs::TryLockError::WouldBlock)
            ) {
                error.context(Failure::Busy)
            } else {
                error.context(Failure::Startup)
            }
        })?;
        let _pin = self.pin_runtime()?;
        let mut stage = "startup";
        let mut prior: Option<String> = None;
        let result = (|| -> Result<()> {
            loop {
                if cancel() {
                    bail!(Failure::Cancelled)
                }
                super::provisioning::recovered(p)?;
                stage = "prepare profile";
                let until = Instant::now() + timeout;
                let setup = control_lock(&p.runtime(), Budget { end: until, cancel })?;
                ensure!(
                    !leased(p)?,
                    "native lease is held. Inspect forma server status before launching another instance"
                );
                if let Some(old) = p.read_record(until)? {
                    let i = self.installed(&old.digest)?;
                    p.clean(&old, &i)?;
                }
                p.retire_untracked()?;
                stage = "validate profile";
                let config = p.validate()?;
                for name in profile::DIRS {
                    dir(&p.root.join(name))?;
                }
                stage = "verify installation";
                let i = self.install(None, false)?;
                ensure!(
                    config.config["experience"] == "none"
                        || p.root.join("experience/resources").is_dir(),
                    "source-only experience. Run forma install --frozen from experience before launching"
                );
                let address = config.address;
                let port = UdpSocket::bind(address).with_context(|| {
                    format!("cannot bind {address}. Stop the other listener or choose another server.toml.port")
                })?;
                let log = p.root.join("logs/server.log");
                if store::safe(&log)? {
                    regular(&log).context("restore a regular profile log")?;
                }
                let mut cmd = native_command(p, &i)?;
                ensure!(
                    config.digest == p.validate()?.digest,
                    "configuration changed while preparing launch. Validate again"
                );
                stage = "launch process";
                Budget { end: until, cancel }.check()?;
                drop(port);
                let mut child = cmd.spawn().context(
                    "cannot start native server. Check executable and system requirements",
                )?;
                emit(json!({"supervisor":"process_created"}));
                let mut authenticated_ready = false;
                let started = (|| -> Result<Record> {
                    let pid = child.id();
                    let mut r = Record {
                        pid,
                        birth: platform::birth(pid, &i.executable)?
                            .context("server exited during launch")?,
                        digest: i.digest.clone(),
                        instance: None,
                        config: config.digest,
                        grace: config.config["shutdown"]["graceSeconds"].as_u64().unwrap(),
                        draining: false,
                        restart: false,
                        ready: false,
                    };
                    stage = "publish initial record";
                    r.write(p, until)?;
                    drop(setup);
                    emit(json!({"supervisor":"initializing"}));
                    let mut cursor = 0;
                    loop {
                        stage = "authenticate readiness";
                        if cancel() {
                            bail!(Failure::Cancelled)
                        }
                        ensure!(
                            child.try_wait()?.is_none(),
                            "server exited before readiness. Inspect profile logs"
                        );
                        if Instant::now() >= until {
                            return Err(anyhow::Error::new(Failure::Timeout).context("startup timeout. Verify protocol 1 discovery, map, resources and networking"));
                        }
                        if store::safe(&p.discovery())? {
                            let _transaction =
                                control_lock(&p.runtime(), Budget { end: until, cancel })?;
                            ensure!(leased(p)?, "discovery appeared without a native lease");
                            let (id, reply) = p.query(&r, &i, Operation::Readiness, until)?;
                            if r.instance.is_none() {
                                ensure!(
                                    prior.as_ref() != Some(&id),
                                    "native instance reused across restart"
                                );
                                r.instance = Some(id);
                                if reply["ready"] != true {
                                    stage = "publish instance record";
                                    r.write(p, until)?;
                                }
                            }
                            if reply["ready"] == true {
                                ensure!(child.try_wait()?.is_none(), "server exited at readiness");
                                r.ready = true;
                                authenticated_ready = true;
                                stage = "publish readiness record";
                                r.write(p, until)?;
                                drop(_transaction);
                                emit(reply);
                                return Ok(r);
                            }
                            ensure!(
                                reply["state"] == "starting",
                                "native startup ended in {}. Check profile logs",
                                reply["state"]
                            );
                            let events = p.query(&r, &i, Operation::Logs(cursor), until);
                            drop(_transaction);
                            if let Ok((_, events)) = events {
                                for event in events["records"].as_array().unwrap() {
                                    cursor = event["sequence"].as_u64().unwrap();
                                    emit(event.clone());
                                }
                            }
                        }
                        thread::sleep(POLL);
                    }
                })();
                let r = match started {
                    Ok(r) => r,
                    Err(e) => {
                        // Once authenticated ready, a publication failure is a
                        // supervision failure. Leave the leased child recoverable.
                        if authenticated_ready {
                            return Err(e.context("ready server left running. Inspect status and stop before starting again"));
                        }
                        // Only the fresh, unreaped Child can be cancelled. Never signal a recorded PID.
                        if child.try_wait()?.is_none() {
                            child
                                .kill()
                                .context("failed to cancel owned startup process")?;
                        }
                        child.wait()?;
                        return Err(e);
                    }
                };
                prior = r.instance.clone();
                let schedule = config.config["shutdown"]["restartUTC"].as_array().unwrap();
                stage = "supervise shutdown";
                if !self.wait(p, &mut child, &r, &i, schedule, cancel, emit)? {
                    return Ok(());
                }
            }
        })();
        if let Err(error) = result {
            let kind = if stage == "supervise shutdown" {
                Failure::Shutdown
            } else {
                Failure::Startup
            };
            let report = json!({"instance":prior,"stage":stage,"code":kind.code()});
            let saved = publish(
                &p.runtime().join(".failure.json"),
                &report,
                Instant::now() + Duration::from_secs(2),
            );
            let error = error.context(stage);
            let error = if error.is::<Failure>() {
                error
            } else {
                error.context(kind)
            };
            if let Err(save) = saved {
                return Err(error.context(format!("could not publish supervisor failure: {save}")));
            }
            return Err(error);
        }
        Ok(())
    }
}
fn minute() -> Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs()
        / 60)
}
impl Manager {
    #[allow(clippy::too_many_arguments)]
    fn wait(
        &self,
        p: &Profile,
        child: &mut Child,
        r: &Record,
        i: &Installation,
        schedule: &[Value],
        cancel: &dyn Fn() -> bool,
        emit: &mut dyn FnMut(Value),
    ) -> Result<bool> {
        let mut last = minute()?;

        let mut requested = false;
        let code = loop {
            if let Some(code) = child.try_wait()? {
                break code;
            }
            let now = minute()?;
            if !requested {
                let time = format!("{:02}:{:02}", now / 60 % 24, now % 60);
                let scheduled = now > last && schedule.iter().any(|v| v == &time) && !cancel();
                if scheduled || cancel() {
                    emit(json!({"supervisor":"stopping"}));
                    if let Err(error) = self.drain_local(p, scheduled) {
                        if error.downcast_ref::<Failure>() == Some(&Failure::Busy) {
                            thread::sleep(POLL);
                            continue;
                        }
                        return Err(error);
                    }
                    requested = true;
                }
            }
            last = last.max(now);
            thread::sleep(POLL);
        };
        let until = Instant::now() + Duration::from_secs(r.grace.max(10));
        while leased(p)? {
            ensure!(
                Instant::now() < until,
                "native lease remained held after exit. Replacement cancelled"
            );
            thread::sleep(POLL);
        }
        let release = Instant::now() + Duration::from_secs(r.grace + 31);
        let _lock = control_lock(
            &p.runtime(),
            Budget {
                end: release,
                cancel: &|| false,
            },
        )
        .context("acquire shutdown transaction")?;
        let record = p
            .read_record(release)?
            .context("missing supervisor record")?;
        ensure!(
            record.instance == r.instance && record.pid == r.pid && record.birth == r.birth,
            "supervisor identity changed"
        );
        p.clean(&record, i)?;
        ensure!(
            code.success() && record.draining,
            "unexpected native exit ({code}). Check profile logs"
        );
        publish(
            &p.runtime().join(".clean-exit.json"),
            &record.exit_identity(),
            release,
        )
        .context("publish clean exit")?;
        emit(json!({"supervisor":"stopped"}));
        Ok(record.restart && !cancel())
    }
}

// Probe without creating or retaining native ownership. Unreal opens with
// share mode zero and DELETE_ON_CLOSE. A leftover unlocked file is harmless.
fn native_command(p: &Profile, i: &Installation) -> Result<Command> {
    let mut cmd = Command::new(&i.executable);
    cmd.current_dir(&p.root)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for key in [
        "SystemRoot",
        "WINDIR",
        "TEMP",
        "TMP",
        "TMPDIR",
        "HOME",
        "LOCALAPPDATA",
        "USERPROFILE",
        "APPDATA",
        "ProgramData",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "SystemDrive",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
        "COMPUTERNAME",
        "USERNAME",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(v) = std::env::var_os(key) {
            cmd.env(key, v);
        }
    }
    #[cfg(unix)]
    {
        let mut arg = std::ffi::OsString::from("-FormaProfile=");
        arg.push(&p.root);
        cmd.arg(arg);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let path = p.root.to_str().context("profile path must be Unicode")?;
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        ensure!(
            path.as_bytes().get(1) == Some(&b':') && !path.contains(['"', '\n', '\r']),
            "use a local Windows profile directory"
        );
        // FParse needs the quote after '='. No shell or untrusted switches.
        cmd.raw_arg(format!("-FormaProfile=\"{path}\""));
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("PATH", PathBuf::from(root).join("System32"));
        }
    }
    cmd.arg("-unattended");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP);
    }
    Ok(cmd)
}
pub(super) fn leased(p: &Profile) -> Result<bool> {
    let path = p.runtime().join("lease");
    match File::open(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        #[cfg(windows)]
        Err(e) if e.raw_os_error() == Some(32) => Ok(true),
        Err(e) => Err(e.into()),
        Ok(file) => {
            if let Err(e) = regular(&path) {
                // Native DELETE_ON_CLOSE can retire the path after open.
                if !store::safe(&path)? {
                    return Ok(false);
                }
                return Err(e);
            }
            match file.try_lock() {
                Ok(()) => Ok(false),
                Err(std::fs::TryLockError::WouldBlock) => Ok(true),
                Err(e) => Err(e.into()),
            }
        }
    }
}
// A nonblocking shared probe cannot be mistaken for exclusive ownership
// by another observer. Only supervise() acquires the exclusive lock.
pub(super) fn supervised(p: &Profile) -> Result<bool> {
    let path = p.runtime().join("supervisor.lock");
    if !store::safe(&path)? {
        return Ok(false);
    }
    regular(&path)?;
    match File::open(path)?.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(e) => Err(e.into()),
    }
}
impl Manager {
    // A direct launch has no supervisor record. Only attach to a live native
    // lease whose kernel image, pipe, discovery and approved installation agree.
    fn direct(&self, p: &Profile, held: Option<&install::VerifiedImage>) -> Result<Record> {
        ensure!(
            leased(p)?,
            "no live native lease. Check status or run forma server start"
        );
        let d = p.discovery_data()?;
        let i = if let Some(held) = held
            && data(&self.root.join("active"), 64)? == held.digest.as_bytes()
        {
            self.recheck_image(held)?
        } else {
            self.install(None, false)?
        };
        let pid = u32::try_from(d["pid"].as_u64().unwrap())?;
        let v = p.validate()?;
        let r = Record {
            pid,
            birth: platform::birth(pid, &i.executable)?.context("direct process exited")?,
            digest: i.digest.clone(),
            instance: Some(d["instance"].as_str().unwrap().into()),
            grace: v.config["shutdown"]["graceSeconds"].as_u64().unwrap(),
            config: v.digest,
            draining: false,
            restart: false,
            ready: true,
        };
        p.discover(&r, &i)?;
        Ok(r)
    }
}
impl Profile {
    fn lifecycle_error(&self, r: &Record, kind: Failure) -> anyhow::Error {
        let report = data(&self.runtime().join(".failure.json"), 4096)
            .ok()
            .and_then(|v| object(&v).ok());
        let stage = report
            .as_ref()
            .filter(|v| v["instance"].as_str() == r.instance.as_deref() && v["code"] == kind.code())
            .and_then(|v| v["stage"].as_str())
            .filter(|s| s.len() <= 64 && s.chars().all(|c| c.is_ascii_lowercase() || c == ' '))
            .unwrap_or("unconfirmed supervisor exit");
        anyhow::Error::new(kind).context(format!(
            "supervisor failed during {stage}. Inspect status and profile logs"
        ))
    }
    fn discovery_data(&self) -> Result<Value> {
        let file = self.discovery();
        regular(&file)?;
        platform::private(&file).context("native discovery must be operator-only")?;
        let d = object(&data(&file, 4096)?)?;
        schema::check(&schema::DISCOVERY, &d, "native discovery")?;
        ensure!(
            d["profile"] == self.name
                && d["fingerprint"] == FINGERPRINT
                && d["protocols"].as_array().unwrap().contains(&json!(1)),
            "incompatible native profile or SDK. Use the signed maintenance build"
        );
        Ok(d)
    }
    fn retire_untracked(&self) -> Result<()> {
        if !store::safe(&self.discovery())? {
            return Ok(());
        }
        let d = self.discovery_data()?;
        let pid = u32::try_from(d["pid"].as_u64().unwrap())?;
        ensure!(
            !platform::exists(pid)? && !leased(self)? && self.discovery_data()? == d,
            "untracked active or changed discovery. Inspect the native instance first"
        );
        fs::remove_file(self.discovery())?;
        Ok(())
    }
}

impl Manager {
    /// Native 09F exclusively owns the ledger, backup, and instance lease.
    /// This command never starts a normal server or retries a migration.
    pub fn import_bans(&self, p: &Profile, empty_history: bool) -> Result<Value> {
        super::provisioning::recovered(p)?;
        let _locks = super::provisioning::offline(p)?;
        let config = p.validate()?;
        let _pin = self.pin_runtime()?;
        let installed = self.install(None, false)?;
        let path = p.root.join("data/moderation.json");
        let present = store::safe(&path)?;
        ensure!(
            present != empty_history,
            "Use --none only after confirming there was never a ban and no ledger exists"
        );
        let prior = if present {
            profile::protected(&path)?;
            let raw = data(&path, 32 << 20)?;
            let old = object(&raw)?;
            ensure!(
                old.as_object().unwrap().len() == 2
                    && old["version"] == 1
                    && old["records"].is_array(),
                "already migrated or ambiguous ledger"
            );
            Some((crate::cache::digest(&raw), old))
        } else {
            None
        };
        let backups = || -> Result<std::collections::BTreeSet<PathBuf>> {
            let mut paths = std::collections::BTreeSet::new();
            let base = p.root.join("data");
            if store::safe(&base)? {
                for file in fs::read_dir(base)? {
                    let f = file?;
                    if f.file_name()
                        .to_str()
                        .and_then(|s| s.strip_prefix("moderation.json.before-"))
                        .is_some_and(|n| n.parse::<u64>().is_ok())
                    {
                        paths.insert(f.path());
                    }
                }
            }
            Ok(paths)
        };
        let before = backups()?;
        let mut cmd = native_command(p, &installed)?;
        cmd.arg(if empty_history {
            "-FormaImportBans=none"
        } else {
            "-FormaImportBans"
        });
        ensure!(
            p.validate()?.digest == config.digest && !leased(p)?,
            "profile changed or server active"
        );
        let status = cmd.status().context("failed to invoke native migration")?;
        ensure!(
            status.success(),
            "native ban migration failed ({status}). Review profile logs and original history before retry"
        );
        profile::protected(&path)?;
        let ledger = object(&data(&path, 32 << 20)?)?;
        deployment::moderation(
            &ledger,
            p.name(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis() as u64,
        )?;
        ensure!(
            !empty_history || ledger["generation"] == 0,
            "unexpected moderation history"
        );
        if let Some((sha, old)) = prior {
            let copies = backups()?;
            let mut new = copies.difference(&before);
            let copy = new.next().context("native migration backup missing")?;
            profile::protected(copy)?;
            ensure!(
                new.next().is_none() && hash_file(copy)? == sha,
                "native migration backup mismatch"
            );
            ensure!(
                old["records"].as_array().unwrap().len()
                    == ledger["records"].as_array().unwrap().len(),
                "migration lost records"
            );
            for (legacy, active) in old["records"]
                .as_array()
                .unwrap()
                .iter()
                .zip(ledger["records"].as_array().unwrap())
            {
                let mut expected = legacy.clone();
                let actor = legacy["by"].as_str().context("legacy actor missing")?;
                expected["by"] = json!(if actor == "operator" {
                    "operator:local".into()
                } else {
                    format!("resource:{actor}")
                });
                if legacy["reason"]
                    .as_str()
                    .is_some_and(|s| s.trim().is_empty())
                {
                    expected["reason"] = json!("no reason was written down");
                }
                ensure!(&expected == active, "migration record mismatch");
            }
        }
        Ok(json!({"profile":p.name(),"generation":ledger["generation"],"migrated":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn transition_and_orphan_reconciliation_are_identity_bound() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let m = Manager::at(tmp.path().join("store"))?;
        let p = m.create(tmp.path(), "local", 7777)?;
        let owner = guard(&p.runtime().join("supervisor.lock"))?;
        assert_eq!(
            m.request(&p, Operation::Status)?["supervisor"],
            "initializing"
        );
        let budget = Budget {
            end: Instant::now() + Duration::from_secs(5),
            cancel: &|| false,
        };
        fs::write(p.record(), b"{}")?;
        assert!(
            m.request(&p, Operation::Health)
                .unwrap_err()
                .to_string()
                .contains("supervisor record")
        );
        fs::remove_file(p.record())?;
        let old = Record {
            pid: 1,
            birth: 2,
            digest: "a".repeat(64),
            instance: Some("a".repeat(32)),
            config: "b".repeat(64),
            grace: 30,
            ready: true,
            draining: true,
            restart: false,
        };
        old.write(&p, budget.end)?;
        let i = Installation {
            digest: old.digest.clone(),
            build: "test".into(),
            executable: tmp.path().join("unused"),
        };
        let refusal = || m.request(&p, Operation::Health).unwrap_err();
        assert_eq!(refusal().downcast_ref::<Failure>(), Some(&Failure::Busy));
        assert_eq!(
            p.retire_orphan(&old, &i, budget)
                .unwrap_err()
                .downcast_ref::<Failure>(),
            Some(&Failure::Busy)
        );
        drop(owner);
        let original = fs::read(p.record())?;
        for key in [
            "instance", "birth", "digest", "config", "restart", "draining",
        ] {
            let mut replacement = serde_json::to_value(&old)?;
            replacement[key] = match key {
                "birth" => json!(3),
                "restart" => json!(true),
                "draining" => json!(false),
                _ => json!("c".repeat(32)),
            };
            publish(&p.record(), &replacement, budget.end)?;
            let err = p.retire_orphan(&old, &i, budget).unwrap_err();
            assert_eq!(
                err.downcast_ref::<Failure>(),
                Some(&Failure::InstanceReplaced)
            );
            assert_eq!(object(&fs::read(p.record())?)?, replacement);
        }
        fs::write(p.record(), &original)?;
        let lease = guard(&p.runtime().join("lease"))?;
        assert!(p.retire_orphan(&old, &i, budget).is_err());
        assert_eq!(fs::read(p.record())?, original);
        drop(lease);
        fs::remove_file(p.record())?;
        p.retire_orphan(&old, &i, budget)?;
        Ok(())
    }

    #[test]
    fn windows_retry_is_bounded_and_classified() -> Result<()> {
        for code in [5, 32, 33] {
            let mut calls = 0;
            metadata_retry(true, Instant::now() + Duration::from_secs(1), || {
                calls += 1;
                if calls < 3 {
                    Err(std::io::Error::from_raw_os_error(code).into())
                } else {
                    Ok(())
                }
            })?;
            assert_eq!(calls, 3);
        }
        for (windows, code) in [(false, 5), (true, 112), (true, 5)] {
            let mut calls = 0;
            let err =
                metadata_retry::<()>(windows, Instant::now() + Duration::from_millis(65), || {
                    calls += 1;
                    Err(std::io::Error::from_raw_os_error(code).into())
                })
                .unwrap_err();
            assert_eq!(
                err.downcast_ref::<std::io::Error>().unwrap().raw_os_error(),
                Some(code)
            );
            if windows && code == 5 {
                assert!((1..=4).contains(&calls))
            } else {
                assert_eq!(calls, 1)
            }
        }
        Ok(())
    }
    #[test]
    fn readers_observe_complete_records_only() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join(".supervisor.json");
        let end = Instant::now() + Duration::from_secs(15);
        publish(&path, &json!({"n":0}), end)?;
        thread::scope(|s| -> Result<()> {
            let reader = || -> Result<()> {
                for _ in 0..100 {
                    let bytes = metadata_retry(cfg!(windows), end, || data(&path, 4096))?;
                    assert!(object(&bytes)?["n"].is_u64());
                }
                Ok(())
            };
            let a = s.spawn(reader);
            let b = s.spawn(reader);

            for n in 1..=50 {
                publish(&path, &json!({"n":n}), end)?;
            }
            a.join().unwrap()?;
            b.join().unwrap()?;
            Ok(())
        })?;
        assert_eq!(object(&data(&path, 4096)?)?["n"], 50);
        assert!(publish(root.path(), &json!({}), end).is_err());
        Ok(())
    }
    #[cfg(windows)]
    #[test]
    fn windows_denied_delete_share_preserves_old_record_then_recovers() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
        let d = tempfile::tempdir()?;
        let path = d.path().join(".supervisor.json");
        let open = || {
            File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(&path)
        };
        store::atomic(&path, b"old")?;
        let reader = open()?;
        let err = store::atomic(&path, b"new").unwrap_err();
        assert!(matches!(
            err.downcast_ref::<std::io::Error>().unwrap().raw_os_error(),
            Some(5 | 32 | 33)
        ));
        assert!(
            publish(
                &path,
                &json!(true),
                Instant::now() + Duration::from_millis(60)
            )
            .is_err()
        );
        assert_eq!(fs::read(&path)?, b"old");
        let release = thread::spawn(move || {
            thread::sleep(Duration::from_millis(130));
            drop(reader)
        });
        publish(&path, &json!(true), Instant::now() + Duration::from_secs(3))?;
        release.join().unwrap();
        assert_eq!(fs::read(&path)?, b"true");
        Ok(())
    }
}
