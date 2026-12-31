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
        self.runtime().join("supervisor.json")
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
        let file = self.discovery();
        platform::private(&file)
            .context("native discovery missing or unprotected. Check protocol 1 support")?;
        let d = object(&data(&file, 4096)?)?;
        schema::check(&schema::DISCOVERY, &d, "native discovery")?;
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
        let Some(mut r) = p.read_record()? else {
            ensure!(
                status && !store::safe(&p.discovery())?,
                "no supervised instance. Verify discovery and use forma server start"
            );
            return Ok(json!({"supervisor":"inactive"}));
        };
        let i = self.running_image(&r.digest)?;
        if !r.alive(&i)? {
            ensure!(status, "server exited. Check logs before restarting");
            return Ok(json!({"supervisor":"stale"}));
        }
        if !r.ready && status {
            return Ok(json!({"supervisor":"initializing"}));
        }
        ensure!(
            r.ready && r.instance.is_some(),
            "waiting for authenticated readiness. Retry after startup"
        );
        let restart = matches!(op, Operation::Restart);
        let stop = matches!(op, Operation::Shutdown | Operation::Restart);
        ensure!(
            !r.draining
                || matches!(
                    op,
                    Operation::Status | Operation::Logs(_) | Operation::Readiness
                ),
            "draining. Wait for exit"
        );
        let deadline = Instant::now() + Duration::from_secs(if stop { r.grace } else { 30 });
        let log_page = matches!(op, Operation::Logs(_));
        let (instance, mut reply) = p.query(&r, &i, op, deadline)?;
        if log_page {
            reply["instance"] = json!(instance);
        }
        if stop {
            r.draining = true;
            r.restart = restart;
            r.write(p)?;
            while r.alive(&i)? {
                ensure!(
                    Instant::now() < deadline,
                    "grace expired after drain acknowledgement. Inspect the server. No forced termination attempted"
                );
                thread::sleep(POLL);
            }
            reply["supervisor"] = json!("process_exited");
            if restart && wait_restart {
                drop(_lock);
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
                        guard(&p.runtime().join("lease")).is_err(),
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
        let _lease = guard(&p.runtime().join("lease"))?;
        loop {
            ensure!(!cancel(), "launch cancelled");
            let setup = guard(&p.runtime().join("control.guard"))?;
            if let Some(old) = p.read_record()? {
                let i = self.installed(&old.digest)?;
                p.clean(&old, &i)?;
            }
            ensure!(
                !store::safe(&p.discovery())?,
                "untracked native discovery. Verify exit and move stale discovery aside"
            );
            let config = p.validate()?;
            for name in profile::DIRS {
                dir(&p.root.join(name))?;
            }
            let i = self.install(None, false)?;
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
            ] {
                if let Some(v) = std::env::var_os(key) {
                    cmd.env(key, v);
                }
            }
            cmd.arg(config.config["map"].as_str().unwrap())
                .arg(format!("-Port={}", address.port()))
                .arg("-unattended")
                .arg("-log");
            let arg = |flag: &str, rel: &str| {
                let mut v = std::ffi::OsString::from(flag);
                v.push(p.root.join(rel));
                v
            };
            cmd.arg(arg("-abslog=", "logs/server.log"))
                .arg(arg("-FormaOperator=", "operator"))
                .arg(arg("-FormaSaved=", "data"));
            if config.config["experience"] != "none" {
                cmd.arg(arg("-FormaExperience=", "experience"));
            }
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
                        let (id, reply) = p.query(&r, &i, Operation::Readiness, until)?;
                        if r.instance.is_none() {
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
        emit(json!({"supervisor":"stopped"}));
        Ok(record.restart && !cancel())
    }
}
