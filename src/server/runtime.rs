use super::*;
use std::{
    net::UdpSocket,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
};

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
    fn write(&self, p: &Profile) -> Result<()> {
        store::atomic(&p.record(), &serde_json::to_vec(self)?)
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
    fn read_record(&self) -> Result<Option<Record>> {
        if !store::safe(&self.record())? {
            return Ok(None);
        }
        let r: Record = serde_json::from_slice(&data(&self.record(), 4096)?)
            .context("damaged supervisor record. Verify server exit before manual recovery")?;
        schema::check(
            &schema::SERVER["properties"]["shutdown"]["properties"]["graceSeconds"],
            &json!(r.grace),
            "record grace",
        )?;
        Ok(Some(r))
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
        ensure!(r.alive(i)?, "server exited before control");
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
                let stream = platform::connect(&runtime, &token, pid)?;
                ensure!(
                    platform::birth(pid, &exe)? == Some(birth),
                    "server process changed during connection"
                );
                let value = control::exchange(stream, instance.clone(), op, deadline)?;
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
        answer.context("management timeout. Re-query status before retrying any change")?
    }
    fn clean(&self, r: &Record, i: &Installation) -> Result<()> {
        ensure!(!r.alive(i)?, "server still running");
        if store::safe(&self.discovery())? {
            ensure!(
                r.instance.is_some(),
                "unconfirmed discovery. Verify server exit and move stale record aside"
            );
            self.discover(r, i)?;
            fs::remove_file(self.discovery())?;
        }
        fs::remove_file(self.record())?;
        Ok(())
    }
}
const POLL: Duration = Duration::from_millis(100);
impl Manager {
    /// A new authenticated connection per operation. Never retries a mutation.
    pub fn request(&self, p: &Profile, op: Operation) -> Result<Value> {
        self.dispatch(p, op, true)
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
        )?;
        Ok(())
    }
    fn dispatch(&self, p: &Profile, op: Operation, wait_restart: bool) -> Result<Value> {
        dir(&p.runtime())?;
        let _lock = guard(&p.runtime().join("control.guard"))?;
        let status = matches!(op, Operation::Status);
        let record = p.read_record()?;
        let owned = supervised(p)?;
        let tracked = record.as_ref().map(|r| (r.pid, r.birth));
        let mut r = match record {
            Some(old)
                if !owned && leased(p)? && !old.alive(&self.running_image(&old.digest)?)? =>
            {
                self.direct(p)?
            }
            Some(old) => old,
            None if leased(p)? => self.direct(p)?,
            None if status => {
                return Ok(
                    json!({"supervisor":if store::safe(&p.discovery())?{"stale"}else{"inactive"}}),
                );
            }
            None => bail!("no live instance. Run forma server start"),
        };
        let i = self.running_image(&r.digest)?;
        if !r.alive(&i)? {
            ensure!(status, "server exited. Check logs before restarting");
            return Ok(json!({"supervisor":"stale"}));
        }
        if !owned && !r.ready && leased(p)? {
            let d = p.discover(&r, &i)?;
            r.instance = Some(d["instance"].as_str().unwrap().into());
            r.ready = true;
        }
        if !r.ready && status {
            return Ok(json!({"supervisor":"initializing"}));
        }
        ensure!(
            r.ready && r.instance.is_some(),
            "waiting for authenticated readiness. Retry after startup"
        );
        let restart = matches!(op, Operation::Restart);
        ensure!(
            !restart || owned,
            "restart requires a live supervisor. Stop this direct or orphaned instance, then use forma server start"
        );
        ensure!(leased(p)?, "native lease missing. Refusing control");
        let stop = matches!(op, Operation::Shutdown | Operation::Restart);
        ensure!(
            !r.draining
                || matches!(
                    op,
                    Operation::Status
                        | Operation::Logs(_)
                        | Operation::Readiness
                        | Operation::Stats
                        | Operation::Health
                ),
            "draining. Wait for exit"
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        let log_page = matches!(op, Operation::Logs(_));
        let mutation = matches!(
            op,
            Operation::Manage(..) | Operation::Refresh | Operation::Kick(..)
        ) || stop;
        let (instance, mut reply) = match p.query(&r, &i, op, deadline) {
            Ok(pair) => pair,
            Err(e) if mutation => {
                let until = Instant::now() + Duration::from_secs(10);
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
                r.write(p)?;
            }
            drop(_lock);
            let deadline = Instant::now() + Duration::from_secs(r.grace.max(10));
            while r.alive(&i)?
                || (leased(p)? && p.read_record()?.is_none_or(|v| v.instance == r.instance))
            {
                ensure!(
                    Instant::now() < deadline,
                    "grace expired after drain acknowledgement. Inspect the server. No forced termination attempted"
                );
                thread::sleep(POLL);
            }
            reply["supervisor"] = json!("process_exited");
            if owned && wait_restart {
                // Only the supervisor can observe the child exit code. Never infer
                // clean shutdown from a disappearing pipe or a released lease.
                let ack = p.runtime().join(".clean-exit.json");
                let until = Instant::now() + Duration::from_secs(10);
                loop {
                    if store::safe(&ack)? && object(&data(&ack, 4096)?)? == r.exit_identity() {
                        break;
                    }
                    ensure!(
                        Instant::now() < until,
                        "clean exit unconfirmed. Inspect supervisor and profile logs"
                    );
                    thread::sleep(POLL);
                }
            }
            if restart && wait_restart {
                let until = Instant::now() + Duration::from_secs(120);
                while Instant::now() < until {
                    if let Some(next) = p.read_record()?
                        && next.ready
                        && next.instance != r.instance
                    {
                        let fresh = self.running_image(&next.digest)?;
                        let (_, confirmed) = p.query(&next, &fresh, Operation::Readiness, until)?;
                        ensure!(confirmed["ready"] == true, "replacement is not ready");
                        return Ok(confirmed);
                    }
                    ensure!(
                        supervised(p)?,
                        "supervisor exited without a replacement. Check logs and run forma server start"
                    );
                    thread::sleep(POLL);
                }
                bail!("replacement startup timed out. Inspect status before retrying")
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
        let _supervisor = guard(&p.runtime().join("supervisor.lock"))?;
        let mut prior = None;
        loop {
            ensure!(!cancel(), "launch cancelled");
            let setup = guard(&p.runtime().join("control.guard"))?;
            ensure!(
                !leased(p)?,
                "native lease is held. Inspect forma server status before launching another instance"
            );
            if let Some(old) = p.read_record()? {
                let i = self.installed(&old.digest)?;
                p.clean(&old, &i)?;
            }
            p.retire_untracked()?;
            let config = p.validate()?;
            for name in profile::DIRS {
                dir(&p.root.join(name))?;
            }
            let i = self.install(None, false)?;
            ensure!(
                config.config["experience"] == "none"
                    || p.root.join("experience/resources").is_dir(),
                "source-only experience. Run forma install --frozen from experience before launching"
            );
            let address = config.address;
            let port=UdpSocket::bind(address).with_context(||{
                format!("cannot bind {address}. Stop the other listener or choose another server.toml.port")
            })?;
            let log = p.root.join("logs/server.log");
            if store::safe(&log)? {
                regular(&log).context("restore a regular profile log")?;
            }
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
            ensure!(
                config.digest == p.validate()?.digest,
                "configuration changed while preparing launch. Validate again"
            );
            drop(port);
            let mut child = cmd
                .spawn()
                .context("cannot start native server. Check executable and system requirements")?;
            emit(json!({"supervisor":"process_created"}));
            let until = Instant::now() + timeout;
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
                r.write(p)?;
                drop(setup);
                emit(json!({"supervisor":"initializing"}));
                let mut cursor = 0;
                loop {
                    ensure!(!cancel(), "startup cancelled");
                    ensure!(
                        child.try_wait()?.is_none(),
                        "server exited before readiness. Inspect profile logs"
                    );
                    ensure!(
                        Instant::now() < until,
                        "startup timeout. Verify protocol 1 discovery, map, resources and networking"
                    );
                    if store::safe(&p.discovery())? {
                        ensure!(leased(p)?, "discovery appeared without a native lease");
                        let (id, reply) = p.query(&r, &i, Operation::Readiness, until)?;
                        if r.instance.is_none() {
                            ensure!(
                                prior.as_ref() != Some(&id),
                                "native instance reused across restart"
                            );
                            r.instance = Some(id);
                            r.write(p)?;
                        }
                        if reply["ready"] == true {
                            ensure!(child.try_wait()?.is_none(), "server exited at readiness");
                            r.ready = true;
                            r.write(p)?;
                            emit(reply);
                            return Ok(r);
                        }
                        ensure!(
                            reply["state"] == "starting",
                            "native startup ended in {}. Check profile logs",
                            reply["state"]
                        );
                        if let Ok((_, events)) = p.query(&r, &i, Operation::Logs(cursor), until) {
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
            if !self.wait(p, &mut child, &r, &i, schedule, cancel, emit)? {
                return Ok(());
            }
        }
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
                        if error.downcast_ref::<std::fs::TryLockError>().is_some() {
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
        let _lock = loop {
            match guard(&p.runtime().join("control.guard")) {
                Ok(f) => break f,
                Err(e) if e.downcast_ref::<std::fs::TryLockError>().is_some() => {
                    ensure!(
                        Instant::now() < release,
                        "timed out waiting for controller to finish. Check server status"
                    );
                    thread::sleep(POLL)
                }
                Err(e) => return Err(e),
            }
        };
        let record = p.read_record()?.context("missing supervisor record")?;
        ensure!(
            record.instance == r.instance && record.pid == r.pid && record.birth == r.birth,
            "supervisor identity changed"
        );
        p.clean(&record, i)?;
        ensure!(
            code.success() && record.draining,
            "unexpected native exit ({code}). Check profile logs"
        );
        store::atomic(
            &p.runtime().join(".clean-exit.json"),
            &serde_json::to_vec(&record.exit_identity())?,
        )?;
        emit(json!({"supervisor":"stopped"}));
        Ok(record.restart && !cancel())
    }
}

// Probe without creating or retaining native ownership. Unreal opens with
// share mode zero and DELETE_ON_CLOSE. A leftover unlocked file is harmless.
fn leased(p: &Profile) -> Result<bool> {
    let path = p.runtime().join("lease");
    match File::open(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        #[cfg(windows)]
        Err(e) if e.raw_os_error() == Some(32) => Ok(true),
        Err(e) => Err(e.into()),
        Ok(file) => {
            regular(&path)?;
            match file.try_lock() {
                Ok(()) => Ok(false),
                Err(std::fs::TryLockError::WouldBlock) => Ok(true),
                Err(e) => Err(e.into()),
            }
        }
    }
}
fn supervised(p: &Profile) -> Result<bool> {
    match guard(&p.runtime().join("supervisor.lock")) {
        Ok(_) => Ok(false),
        Err(e)
            if matches!(
                e.downcast_ref::<std::fs::TryLockError>(),
                Some(std::fs::TryLockError::WouldBlock)
            ) =>
        {
            Ok(true)
        }
        Err(e) => Err(e),
    }
}
impl Manager {
    // A direct launch has no supervisor record. Only attach to a live native
    // lease whose kernel image, pipe, discovery and approved installation agree.
    fn direct(&self, p: &Profile) -> Result<Record> {
        ensure!(
            leased(p)?,
            "no live native lease. Check status or run forma server start"
        );
        let d = p.discovery_data()?;
        let i = self.install(None, false)?;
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
