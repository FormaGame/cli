//! Only this standalone component-test binary can act as the synthetic server.
#[cfg(not(unix))]
fn main() {}
#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--store") {
        let data = std::path::PathBuf::from(std::env::args_os().nth(4).unwrap());
        let lock = std::fs::File::create(data.join("manager.lock"))?;
        lock.try_lock()?;
        for _ in 0..300 {
            if data.join("stop").exists() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        anyhow::bail!("test Manager timed out")
    }
    if std::env::args()
        .nth(1)
        .is_some_and(|arg| arg.starts_with("-FormaProfile="))
    {
        component::peer()
    } else {
        component::test()
    }
}
#[cfg(unix)]
mod component {
    use anyhow::{Context, Result, ensure};
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        env, fs,
        io::{BufRead, BufReader, Read, Write},
        net::UdpSocket,
        os::unix::{fs::PermissionsExt, net::UnixListener},
        path::Path,
        process::{Command, Stdio},
        time::Duration,
    };
    const FP: &str = "9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5";
    fn sha(data: &[u8]) -> String {
        format!("{:x}", Sha256::digest(data))
    }
    pub fn peer() -> Result<()> {
        let profile = env::current_dir()?;
        if let Some(mode) = env::args().nth(3) {
            ensure!(
                env::args().count() == 4
                    && env::args().nth(1) == Some(format!("-FormaProfile={}", profile.display()))
                    && env::args().nth(2).as_deref() == Some("-unattended")
            );
            ensure!(env::var_os("FAKE_SECRET").is_none());
            let lease = fs::File::create("runtime/lease")?;
            lease.try_lock()?;
            let ledger = Path::new("data/moderation.json");
            let records = match mode.as_str() {
                "-FormaImportBans" => {
                    let old: Value = serde_json::from_slice(&fs::read(ledger)?)?;
                    ensure!(old["records"][0]["by"] == "operator");
                    fs::copy(ledger, ledger.with_file_name("moderation.json.before-1000"))?;
                    let mut records = old["records"].clone();
                    records[0]["by"] = json!("operator:local");
                    records
                }
                "-FormaImportBans=none" => {
                    ensure!(!ledger.exists());
                    json!([])
                }
                _ => anyhow::bail!("unexpected migration switch"),
            };
            fs::write(
                ledger,
                serde_json::to_vec(
                    &json!({"version":1,"profile":profile.file_name().unwrap().to_str().unwrap(),"records":records,"generation":records.as_array().unwrap().len()}),
                )?,
            )?;
            return Ok(());
        }
        ensure!(
            env::args().skip(1).collect::<Vec<_>>()
                == [
                    format!("-FormaProfile={}", profile.display()),
                    "-unattended".into()
                ]
        );
        ensure!(env::var_os("FAKE_SECRET").is_none());
        if profile.join("fail").exists() {
            std::thread::sleep(Duration::from_millis(180));
            return Ok(());
        }
        if profile.join("stall").exists() {
            std::thread::sleep(Duration::from_secs(10));
            return Ok(());
        }
        let lease = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open("runtime/lease")?;
        lease.try_lock()?;
        let pid = std::process::id();
        let instance = format!("{pid:032x}");
        let path = profile.join("runtime").join(&instance);
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let name = profile.file_name().unwrap().to_str().unwrap();
        let mut file = tempfile::NamedTempFile::new_in("runtime")?;
        serde_json::to_writer(
            &mut file,
            &json!({"schema":1,"buildId":if profile.join("second").exists(){"test.second"}else{"test.peer"},"profile":name,"framework":"1.0.0","protocols":[1],"fingerprint":FP,"pid":pid,"instance":instance,"endpoint":instance}),
        )?;
        file.persist(format!("runtime/{name}.json"))?;
        let mut started = false;
        let mut restarted = false;
        for stream in listener.incoming() {
            let mut s = stream?;
            if profile.join("crash").exists() {
                std::process::exit(3)
            }
            let mut id = 0;
            loop {
                let mut n = [0; 4];
                if s.read_exact(&mut n).is_err() {
                    break;
                }
                let mut buf = vec![0; u32::from_le_bytes(n) as usize];
                s.read_exact(&mut buf)?;
                let req: Value = serde_json::from_slice(&buf)?;
                id += 1;
                ensure!(req["instance"] == instance && req["id"] == id);
                let method = req["method"].as_str().unwrap();
                ensure!((id == 1) == (method == "hello"));
                if method == "logs.read" && profile.join("interrupt-once").exists() {
                    fs::remove_file(profile.join("interrupt-once"))?;
                    break;
                }
                let error = match method {
                    "resources.manage" if profile.join("conflict").exists() => Some("conflict"),
                    "resources.manage"
                        if req["body"]["action"] == "reload" && profile.join("busy").exists() =>
                    {
                        Some("restart_required")
                    }
                    "players.kick" => Some("not_found"),
                    _ => None,
                };
                if let Some(code) = error {
                    let reply = serde_json::to_vec(
                        &json!({"kind":"error","code":code,"id":id,"method":method,"instance":instance,"v":1}),
                    )?;
                    s.write_all(&(reply.len() as u32).to_le_bytes())?;
                    s.write_all(&reply)?;
                    break;
                }
                let body = match method {
                    "hello" => {
                        ensure!(req["body"]["fingerprint"] == FP);
                        json!({"selected":1,"methods":["hello","health","stats","config.validate","players.list","players.kick","status","logs.read","readiness","shutdown","restart","resources.list","resources.manage"]})
                    }
                    "health" => json!({"alive":true,"uptimeMs":3216}),
                    "stats" => {
                        json!({"tickUs":3647,"memoryBytes":361033728,"rxBytes":0,"txBytes":0})
                    }
                    "players.list" => json!({"players":[]}),
                    "config.validate" => {
                        ensure!(req["body"]["sha256"] == sha(&fs::read("server.toml")?));
                        json!({"valid":true,"issues":[]})
                    }
                    "logs.read" if req["body"]["after"] == 1 && restarted => {
                        json!({"dropped":0,"records":[{"code":"manage.restart","source":"demo.echo","level":"info","sequence":2,"timeMs":6}]})
                    }
                    "logs.read" if req["body"]["after"] != 0 => json!({"dropped":0,"records":[]}),
                    "status" => {
                        json!({"state":"ready","players":0,"capacity":1,"maintenance":false})
                    }
                    "readiness" if !started => {
                        started = true;
                        json!({"state":"starting","ready":false})
                    }
                    "readiness" => {
                        // Simulate a permanent failure between the native ready
                        // response and the supervisor's atomic publication.
                        if profile.join("block-publication").exists() {
                            fs::rename("runtime/.supervisor.json", "runtime/previous")?;
                            fs::create_dir("runtime/.supervisor.json")?;
                        }
                        json!({"state":"ready","ready":true})
                    }
                    "logs.read" => {
                        json!({"dropped":0,"records":[{"code":"loading_world","source":"engine","level":"info","sequence":1,"timeMs":5}]})
                    }
                    "resources.list" => {
                        json!({"resources":[{"resource":"demo.echo","generation":7,"state":"running"}]})
                    }
                    "resources.manage" if req["body"]["action"] == "refresh" => {
                        json!({"changed":false,"generation":0})
                    }
                    "resources.manage" => {
                        ensure!(req["body"]["generation"] == 7);
                        restarted |= req["body"]["action"] == "restart";
                        json!({"changed":true,"generation":8})
                    }
                    "shutdown" | "restart" => json!({"state":"draining"}),
                    _ => unreachable!(),
                };
                if method == "status" && profile.join("uncorrelated").exists() {
                    id += 1;
                }
                let reply = serde_json::to_vec(
                    &json!({"body":body,"kind":"result","id":id,"method":method,"instance":instance,"v":1}),
                )?;
                s.write_all(&(reply.len() as u32).to_le_bytes())?;
                s.write_all(&reply)?;
                if matches!(method, "shutdown" | "restart") {
                    fs::remove_file(path)?;
                    fs::remove_file("runtime/lease")?;
                    return Ok(());
                }
            }
        }
        Ok(())
    }
    fn cli(path: &Path, root: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_forma"));
        cmd.current_dir(path)
            .env("FORMA_DATA_DIR", root.join("store"))
            .env("FAKE_SECRET", "fixture")
            .args(["server", "--json"])
            .args(args);
        cmd
    }
    pub fn test() -> Result<()> {
        let temp = tempfile::Builder::new()
            .prefix("ë test ")
            .tempdir_in("/tmp")?;
        let root = temp.path();
        let run = |args: &[&str], success: bool| -> Result<Value> {
            let output = cli(root, root, args).output()?;
            let raw = String::from_utf8(output.stdout)?;
            ensure!(
                output.status.success() == success,
                "{args:?}: {raw} {}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(serde_json::from_str(
                raw.lines().last().context("no result")?,
            )?)
        };
        let bundle = root.join("bundle");
        fs::create_dir(&bundle)?;
        fs::set_permissions(&bundle, fs::Permissions::from_mode(0o700))?;
        let mut zip = zip::ZipWriter::new(fs::File::create(bundle.join("server.zip"))?);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let idle = env::var_os("FORMA_SERVER_IDLE").is_some();
        let mut exe = fs::read(env::current_exe()?)?;
        if idle {
            exe.resize(128 * 1024 * 1024, 0);
        }
        zip.start_file("bin/peer", opts)?;
        zip.write_all(&exe)?;
        zip.start_file("bin/data", opts)?;
        zip.write_all(b"foo")?;
        zip.finish()?;
        let bytes = fs::read(bundle.join("server.zip"))?;
        let mut doc = json!({"schema":1,"kind":"forma-server","provenance":{"state":"clean","patchSha256":null,"channel":"engineering"},"framework":"1.0.0","fingerprint":FP,"buildId":"test.peer","revision":"1".repeat(40),"configuration":"Development",
      "engine":{"distribution":"source","revision":"2".repeat(40),"version":"5.8.4","metadata":"fixture","changelist":1},
      "platform":if cfg!(target_os="macos"){"Mac"}else{"Linux"},"architecture":if cfg!(target_arch="aarch64"){"arm64"}else{"x86_64"},
      "requirements":{"os":sysinfo::System::long_os_version(),"dependencies":[],"freeBytes":bytes.len(),"management":1},
      "sha256":sha(&bytes),"bytes":bytes.len(),"entrypoint":"bin/peer","requiredFiles":[{"path":"bin/peer","sha256":sha(&exe),"bytes":exe.len()},{"path":"bin/data","sha256":sha(b"foo"),"bytes":3}]});
        let key = Ed25519KeyPair::from_seed_unchecked(
            &ring::rand::generate::<[u8; 32]>(&ring::rand::SystemRandom::new())
                .unwrap()
                .expose(),
        )
        .unwrap();
        let public = key.public_key().as_ref();
        let sign = |doc: &Value| -> Result<String> {
            let raw = serde_json::to_vec(doc)?;
            fs::write(bundle.join("artifact.json"), &raw)?;
            fs::write(
                bundle.join("artifact.sig"),
                serde_json::to_vec(
                    &json!({"schema":1,"signature":STANDARD.encode(key.sign(&raw)),"key_id":sha(public),"algorithm":"Ed25519"}),
                )?,
            )?;
            Ok(sha(&raw))
        };
        let apply = |id: &str, ok: bool| {
            run(
                &[
                    "install",
                    "--artifact",
                    "bundle",
                    "--public-key",
                    &STANDARD.encode(public),
                    "--manifest-sha256",
                    id,
                ],
                ok,
            )
        };
        run(&["install"], false)?;
        for (field, value) in [
            ("platform", "Win64"),
            (
                "fingerprint",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            ),
            ("entrypoint", "missing"),
        ] {
            let mut bad = doc.clone();
            bad[field] = json!(value);
            apply(&sign(&bad)?, false)?;
        }
        let pin = sign(&doc)?;
        fs::write(bundle.join("artifact.sig"), "{}")?;
        apply(&pin, false)?;
        sign(&doc)?;
        fs::write(bundle.join("unexpected"), "")?;
        apply(&pin, false)?;
        fs::remove_file(bundle.join("unexpected"))?;
        for proof in [
            json!({"channel":"production","state":"clean","patchSha256":null}),
            json!({"channel":"engineering","state":"modified","patchSha256":null}),
            json!({"channel":"engineering","state":"modified","patchSha256":sha(&[])}),
        ] {
            let mut bad = doc.clone();
            bad["provenance"] = proof;
            apply(&sign(&bad)?, false)?;
        }
        sign(&doc)?;
        apply(&pin, true)?;
        let store = root.join("store/framework-1/servers");
        let lease = fs::File::open(store.join("install.guard"))?;
        lease.try_lock()?;
        apply(&pin, false)?;
        drop(lease);
        let interrupted = store.join("installs/.incoming-crashed");
        fs::create_dir(&interrupted)?;
        fs::write(interrupted.join("partial"), "truncated")?;
        let binary = store.join(format!("installs/1.0.0-{pin}/payload/bin/peer"));
        fs::rename(&binary, binary.with_extension("old"))?;
        run(&["install"], false)?;
        fs::rename(binary.with_extension("old"), &binary)?;
        doc["revision"] = json!("3".repeat(40));
        apply(&sign(&doc)?, false)?;
        doc["buildId"] = json!("test.second");
        let next = sign(&doc)?;
        fs::write(bundle.join("server.zip"), "truncated")?;
        apply(&next, false)?;
        ensure!(run(&["install"], true)?["manifestSha256"] == pin);
        fs::write(bundle.join("server.zip"), &bytes)?;
        run(
            &[
                "update",
                "--check",
                "--artifact",
                "bundle",
                "--public-key",
                &STANDARD.encode(public),
                "--manifest-sha256",
                &next,
            ],
            true,
        )?;
        ensure!(run(&["install"], true)?["manifestSha256"] == pin);
        // A separate installer store, the real approved packs and an
        // independently signed test runtime. No Manager binary is launched.
        if let Some(packs) = env::var_os("FORMA_PACKS") {
            let combined = root.join("combined");
            let manager = combined.join("manager");
            fs::create_dir_all(&manager)?;
            fs::set_permissions(&combined, fs::Permissions::from_mode(0o700))?;
            fs::create_dir(combined.join("server"))?;
            fs::set_permissions(combined.join("server"), fs::Permissions::from_mode(0o700))?;
            for file in ["artifact.json", "artifact.sig", "server.zip"] {
                fs::copy(bundle.join(file), combined.join("server").join(file))?;
            }
            for rel in [
                "recipes",
                "packages/forma.empty",
                "fixtures/voting/operator",
                "fixtures/voting/experience/packages/voting",
            ] {
                let path = Path::new(&packs).join(rel);
                for item in walkdir::WalkDir::new(&path) {
                    let item = item?;
                    let target = combined
                        .join("packs")
                        .join(rel)
                        .join(item.path().strip_prefix(&path)?);
                    if item.file_type().is_dir() {
                        fs::create_dir_all(target)?;
                    } else {
                        fs::copy(item.path(), target)?;
                    }
                }
            }
            let program = manager.join("forma-manager");
            fs::copy(env::current_exe()?, &program)?;
            let mut receipt = json!({"channel":"engineering","kind":"manager","framework":"1.0.0","fingerprint":FP,"management":1,"buildId":"manager.test","sha256":sha(&fs::read(&program)?),"platform":doc["platform"],"architecture":doc["architecture"]});
            let raw = serde_json::to_vec(&receipt)?;
            fs::write(manager.join("manifest.json"), &raw)?;
            receipt["manifestSha256"] = json!(sha(&raw));
            let mut server = receipt.clone();
            server["kind"] = json!("server");
            server["sha256"] = json!(sha(&bytes));
            server["manifestSha256"] = json!(next);
            server["buildId"] = doc["buildId"].clone();
            let inventory = serde_json::to_vec(
                &json!({"schema":1,"components":[server,receipt],"generation":1,"profiles":{}}),
            )?;
            fs::write(combined.join("inventory.json"), &inventory)?;
            let home = root.join("bundle-store");
            fs::create_dir(&home)?;
            let other = |args: &[&str], success: bool| -> Result<()> {
                let o = cli(&home, &home, args).output()?;
                ensure!(
                    o.status.success() == success,
                    "{args:?} {} {}",
                    String::from_utf8_lossy(&o.stdout),
                    String::from_utf8_lossy(&o.stderr)
                );
                Ok(())
            };
            let bundle_args = [
                "bundle",
                "../combined",
                "--public-key",
                &STANDARD.encode(public),
                "--inventory-sha256",
                &sha(&inventory),
            ];
            other(&bundle_args, true)?;
            other(&["create", "my-server"], true)?;
            other(&["create", "voting", "--recipe", "forma.voting"], true)?;
            other(&["doctor", "--profile", "voting"], true)?;
            other(&["create", "voting"], false)?;
            other(&["remove-unused", &next], false)?;
            let base = home.join("store/framework-1");
            let embedded = forma::server::Manager::at(base.join("servers"))?;
            let data = base.join("manager");
            fs::create_dir(&data)?;
            fs::set_permissions(&data, fs::Permissions::from_mode(0o700))?;
            let foreign = fs::File::create(data.join("manager.lock"))?;
            foreign.try_lock()?;
            ensure!(embedded.ensure_manager().is_err());
            drop(foreign);
            embedded.ensure_manager()?;
            embedded.ensure_manager()?;
            fs::write(data.join("stop"), "")?;
            let lock = fs::File::open(data.join("manager.lock"))?;
            lock.lock_shared()?;
            drop(lock);
            fs::remove_file(&program)?;
            fs::write(&program, b"tampered")?;
            other(&["doctor"], false)?;
            other(&bundle_args, false)?;
            let m = forma::server::Manager::at(store.clone())?;
            let installed = m.install(
                Some(&forma::server::Source {
                    directory: bundle.clone(),
                    key: STANDARD.encode(public),
                    digest: next.clone(),
                }),
                false,
            )?;
            ensure!(installed.digest == next && m.installations()?.len() == 2);
            m.activate_installed(&pin)?;
            let usage = fs::File::create(store.join("in-use.guard"))?;
            usage.try_lock_shared()?;
            ensure!(m.remove_unused(&next).is_err());
            drop(usage);
            let extra = store
                .join("installs")
                .join(format!("1.0.0-{next}"))
                .join("unexpected");
            fs::write(&extra, "keep")?;
            ensure!(m.remove_unused(&next).is_err() && extra.exists());
            fs::remove_file(extra)?;
            m.remove_unused(&next)?;
            ensure!(m.installations()?.len() == 1);
        }
        run(&["new", "old"], true)?;
        let ledger = root.join("old/data/moderation.json");
        run(&["import-bans", "old"], false)?;
        let legacy = serde_json::to_vec(
            &json!({"version":1,"records":[{"action":"ban","atMs":1000,"by":"operator","id":"9".repeat(32),"player":"8f83940f-458b-fc4e-9349-44a0fbe2c2ae","reason":"conduct","untilMs":0}]}),
        )?;
        fs::write(&ledger, &legacy)?;
        run(&["import-bans", "old", "--none"], false)?;
        let held = fs::File::create(root.join("old/runtime/lease"))?;
        held.try_lock()?;
        run(&["import-bans", "old"], false)?;
        drop(held);
        run(&["import-bans", "old"], true)?;
        ensure!(fs::read(ledger.with_file_name("moderation.json.before-1000"))? == legacy);
        run(&["import-bans", "old"], false)?;
        run(&["new", "unused"], true)?;
        run(&["import-bans", "unused", "--none"], true)?;
        let address = UdpSocket::bind("127.0.0.1:0")?;
        let port = address.local_addr()?.port().to_string();
        run(&["new", "local", "--port", &port], true)?;
        let p = root.join("local");
        let profile = |args: &[&str], ok: bool| {
            let mut cmd = vec!["--profile", "local"];
            cmd.extend(args);
            run(&cmd, ok)
        };
        profile(&["validate", "--require-install"], true)?;
        ensure!(
            profile(&["start"], false)?["error"]
                .as_str()
                .unwrap()
                .contains("bind")
        );
        drop(address);
        for marker in ["fail", "stall"] {
            fs::write(p.join(marker), "")?;
            // The deadline includes full installation verification. Give the
            // stalled peer time to publish its identity even on debug CI.
            let timeout = if marker == "stall" { "4" } else { "1" };
            let error = profile(&["start", "--timeout", timeout], false)?;
            if marker == "stall" {
                ensure!(
                    error["code"] == "timeout"
                        && error["error"]
                            .as_str()
                            .unwrap()
                            .contains("authenticate readiness"),
                    "{error}"
                );
            }
            fs::remove_file(p.join(marker))?;
        }
        ensure!(profile(&["status"], true)?["supervisor"] == "stale");
        let mut supervisor = cli(&p, root, &["start", "--timeout", "15"])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut lines = BufReader::new(supervisor.stdout.take().unwrap()).lines();
        for field in ["process_created", "initializing", "loading_world", "ready"] {
            let line = lines.next().context("supervisor exited")??;
            ensure!(line.contains(field), "expected {field}, got {line}");
        }
        profile(&["start"], false)?;
        ensure!(profile(&["status"], true)?["state"] == "ready");
        fs::write(p.join("uncorrelated"), "")?;
        ensure!(profile(&["status"], false)?["code"] == "invalid_response");
        fs::remove_file(p.join("uncorrelated"))?;
        let discovery = p.join("runtime/local.json");
        let bytes = fs::read(&discovery)?;
        let mut spoof: Value = serde_json::from_slice(&bytes)?;
        spoof["pid"] = json!(std::process::id());
        fs::write(&discovery, serde_json::to_vec(&spoof)?)?;
        profile(&["stop"], false)?;
        fs::write(&discovery, bytes)?;
        profile(&["logs"], true)?;
        if !idle {
            // Exercise cached verification through a real reader process. Keep
            // the peer independent of the CLI library and its debug image size.
            let mut watcher = cli(&p, root, &["logs", "--follow"])
                .stdout(Stdio::piped())
                .spawn()?;
            let mut pages = BufReader::new(watcher.stdout.take().unwrap()).lines();
            ensure!(
                pages
                    .next()
                    .context("missing initial page")??
                    .contains("loading_world")
            );
            {
                let control = fs::File::open(p.join("runtime/control.guard"))?;
                control.lock()?;
                fs::rename(&binary, binary.with_extension("pinned"))?;
                fs::copy(binary.with_extension("pinned"), &binary)?;
            }
            for _ in 0..200 {
                if watcher.try_wait()?.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            fs::rename(binary.with_extension("pinned"), &binary)?;
            if watcher.try_wait()?.is_none() {
                watcher.kill()?;
                watcher.wait()?;
                anyhow::bail!("reader accepted a replaced executable");
            }
            ensure!(watcher.wait()?.code() == Some(1));
            let error = pages.last().context("missing verification failure")??;
            ensure!(error.contains("verified executable changed"), "{error}");
            fs::write(p.join("interrupt-once"), "")?;
        }
        let mut follow = cli(&p, root, &["logs", "--follow"])
            .stdout(Stdio::piped())
            .spawn()?;
        let line = BufReader::new(follow.stdout.take().unwrap())
            .lines()
            .next()
            .context("no log page")??;
        ensure!(line.contains("loading_world"));
        ensure!(!p.join("interrupt-once").exists());
        if idle {
            // This isolated follower is the only subprocess reaped in the interval.
            let cpu = || -> Result<f64> {
                let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
                ensure!(unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &mut usage) } == 0);
                let sec = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
                Ok(sec(usage.ru_utime) + sec(usage.ru_stime))
            };
            let before = cpu()?;
            let start = std::time::Instant::now();
            std::thread::sleep(Duration::from_secs(31));
            ensure!(unsafe { libc::kill(follow.id() as i32, libc::SIGINT) } == 0);
            ensure!(follow.wait()?.success());
            let wall = start.elapsed().as_secs_f64();
            let used = cpu()? - before;
            eprintln!(
                "idle follow: {used:.4}s CPU / {wall:.3}s elapsed = {:.3}% of one core (includes initial page)",
                100. * used / wall
            );
            profile(&["stop"], true)?;
            ensure!(supervisor.wait()?.success());
            return Ok(());
        }
        // Signal only the live child we started, never a discovery PID.
        ensure!(unsafe { libc::kill(follow.id() as i32, libc::SIGINT) } == 0);
        ensure!(follow.wait()?.success());
        ensure!(profile(&["health"], true)?["alive"] == true);
        ensure!(profile(&["stats"], true)?["tickUs"] == 3647);
        ensure!(profile(&["players"], true)?["players"] == json!([]));
        ensure!(
            profile(
                &[
                    "kick",
                    "51f8371b-4c9c-40e3-9478-39b95d6a5d55",
                    "f596f7a1483d4354049909abbcf603cd"
                ],
                false
            )?["code"]
                == "not_found"
        );
        profile(
            &["validate-config", &sha(&fs::read(p.join("server.toml"))?)],
            true,
        )?;
        fs::write(p.join("busy"), "")?;
        ensure!(
            profile(&["resources", "reload", "demo.echo"], false)?["code"] == "restart_required"
        );
        fs::remove_file(p.join("busy"))?;
        fs::write(p.join("conflict"), "")?;
        let denied = profile(&["resources", "reload", "demo.echo"], false)?;
        ensure!(
            denied["code"] == "conflict"
                && denied["error"].as_str().unwrap().contains("generation")
        );
        fs::remove_file(p.join("conflict"))?;
        for action in ["start", "stop", "restart", "ensure", "reload"] {
            let missing = profile(&["resources", action, "demo.nobody"], false)?;
            ensure!(missing["code"] == "not_found", "{action}: {missing}");
            ensure!(profile(&["resources", action, "demo.echo"], true)?["generation"] == 8);
        }
        profile(&["resources", "refresh"], true)?;
        run(
            &[
                "update",
                "--artifact",
                "bundle",
                "--public-key",
                &STANDARD.encode(public),
                "--manifest-sha256",
                &next,
            ],
            true,
        )?;
        let record = || -> Result<Value> {
            Ok(serde_json::from_slice(&fs::read(
                p.join("runtime/.supervisor.json"),
            )?)?)
        };
        ensure!(record()?["digest"] == pin);
        fs::write(p.join("second"), "")?;
        profile(&["restart"], true)?;
        ensure!(record()?["digest"] == next);
        profile(&["stop"], true)?;
        ensure!(supervisor.wait()?.success());
        let mut foreground = cli(&p, root, &["start", "--timeout", "15"])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut events = BufReader::new(foreground.stdout.take().unwrap()).lines();
        for _ in 0..3 {
            events.next().context("missing progress")??;
        }
        ensure!(
            events
                .next()
                .context("missing readiness")??
                .contains("ready")
        );
        // Signal only this test's own unreaped foreground process.
        ensure!(unsafe { libc::kill(foreground.id() as i32, libc::SIGINT) } == 0);
        ensure!(foreground.wait()?.success());
        ensure!(profile(&["status"], true)?["supervisor"] == "inactive");
        let launch = || -> Result<std::process::Child> {
            let mut child = cli(&p, root, &["start", "--timeout", "15"])
                .stdout(Stdio::piped())
                .spawn()?;
            let mut out = BufReader::new(child.stdout.as_mut().unwrap()).lines();
            for _ in 0..4 {
                let line = out.next().context("failed launch")??;
                ensure!(!line.contains("error"), "{line}");
            }
            Ok(child)
        };
        let mut orphan = launch()?;
        orphan.kill()?;
        orphan.wait()?;
        profile(&["start"], false)?;
        ensure!(profile(&["restart"], false)?["code"] == "unavailable");
        profile(&["status"], true)?;
        profile(&["stop"], true)?;
        for _ in 0..2 {
            ensure!(profile(&["status"], true)?["supervisor"] == "inactive");
        }
        // Mirror Manager's offline edit gate immediately after orphan stop.
        {
            let owner = fs::File::open(p.join("runtime/supervisor.lock"))?;
            owner.try_lock()?;
            let control = fs::File::open(p.join("runtime/control.guard"))?;
            control.try_lock()?;
            for path in ["lease", ".supervisor.json", "local.json"] {
                ensure!(!p.join("runtime").join(path).try_exists()?, "{path}");
            }
            let config = p.join("server.toml");
            fs::write(
                &config,
                format!("{}\n# offline edit\n", fs::read_to_string(&config)?),
            )?;
        }
        profile(&["validate"], true)?;
        let mut unexpected = launch()?;
        // A direct native exit without acknowledged drain must fail supervision.
        fs::write(p.join("crash"), "")?;
        profile(&["status"], false)?;
        ensure!(!unexpected.wait()?.success());
        fs::remove_file(p.join("crash"))?;
        let exe = store.join(format!("installs/1.0.0-{next}/payload/bin/peer"));
        let mut direct = Command::new(exe)
            .current_dir(&p)
            .arg(format!("-FormaProfile={}", p.canonicalize()?.display()))
            .arg("-unattended")
            .spawn()?;
        for _ in 0..100 {
            if discovery.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        profile(&["status"], true)?;
        profile(&["start"], false)?;
        profile(&["restart"], false)?;
        profile(&["stop"], true)?;
        ensure!(direct.wait()?.success());
        ensure!(serde_json::from_slice::<Value>(&fs::read(&discovery)?)?["pid"] == direct.id());
        fs::set_permissions(&discovery, fs::Permissions::from_mode(0o600))?;
        let mut recovered = launch()?;
        let mut events = BufReader::new(recovered.stdout.take().unwrap());
        let drain = std::thread::spawn(move || std::io::copy(&mut events, &mut std::io::sink()));
        let stress = env::var_os("FORMA_SERVER_STRESS").is_some();
        let cycles = if stress { 50 } else { 1 };
        let ended = |child: &mut std::process::Child| -> Result<()> {
            for _ in 0..400 {
                if let Some(status) = child.try_wait()? {
                    ensure!(
                        status.code() == Some(1),
                        "unexpected follower exit {status}"
                    );
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            child.kill()?;
            child.wait()?;
            anyhow::bail!("log reader did not retire its cursor")
        };
        let following = || -> Result<_> {
            let mut child = cli(&p, root, &["logs", "--follow"])
                .stdout(Stdio::piped())
                .spawn()?;
            let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
            let first: Value =
                serde_json::from_str(&lines.next().context("no initial log page")??)?;
            ensure!(
                first["instance"] == record()?["instance"],
                "unexpected log identity: {first}"
            );
            Ok((child, lines))
        };
        let other_port = UdpSocket::bind("127.0.0.1:0")?
            .local_addr()?
            .port()
            .to_string();
        run(&["new", "other", "--port", &other_port], true)?;
        fs::write(root.join("other/second"), "")?;
        let mut other = cli(&root.join("other"), root, &["start"])
            .stdout(Stdio::piped())
            .spawn()?;
        let mut other_lines = BufReader::new(other.stdout.take().unwrap()).lines();
        for _ in 0..4 {
            other_lines.next().context("other profile failed")??;
        }
        let path = p.join("runtime/control.guard");
        let (mut follower, mut lines) = following()?;
        let guard = fs::File::open(&path)?;
        guard.lock()?;
        run(&["--profile", "other", "status"], true)?;
        run(&["--profile", "other", "stop"], true)?;
        ensure!(other.wait()?.success());
        ensure!(follower.try_wait()?.is_none());
        drop(guard);
        let rounds = if stress { 25 } else { 1 };
        std::thread::scope(|scope| -> Result<()> {
            let mut jobs = vec![];
            for args in [
                &["status"][..],
                &["resources", "list"],
                &["resources", "restart", "demo.echo"],
                &["resources", "ensure", "demo.echo"],
            ] {
                let request = &profile;
                jobs.push(scope.spawn(move || -> Result<()> {
                    for _ in 0..rounds {
                        request(args, true)?;
                    }
                    Ok(())
                }));
            }
            for job in jobs {
                job.join().unwrap()?;
            }
            Ok(())
        })?;
        ensure!(
            follower.try_wait()?.is_none(),
            "follow died during contention"
        );
        // Observe a real post-contention log page, not only a live reader process.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let event = lines.next();
            let _ = tx.send((event, lines));
        });
        let (event, rest) = rx.recv_timeout(Duration::from_secs(30))?;
        lines = rest;
        ensure!(
            event
                .context("no post-contention event")??
                .contains("manage.restart")
        );
        // Keep separate CLI processes querying throughout drain, retirement,
        // replacement launch and readiness publication, not just before restart.
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| -> Result<()> {
            use std::sync::atomic::Ordering;
            let mut readers = vec![];
            for args in [
                &["status"][..],
                &["stats"],
                &["health"],
                &["resources", "list"],
                &["logs"],
            ] {
                let done = &done;
                let p = &p;
                readers.push(scope.spawn(move || -> Result<()> {
                    let mut counts = std::collections::BTreeMap::new();
                    loop {
                        let result = cli(p, root, args).output()?;
                        let v: Value = serde_json::from_slice(&result.stdout)?;
                        let code = if result.status.success() {
                            ensure!(v["ok"] == true);
                            "ok"
                        } else {
                            ensure!(result.status.code() == Some(1) && v["ok"] == false);
                            v["code"].as_str().context("unclassified refusal")?
                        };
                        ensure!(
                            matches!(code, "ok" | "busy" | "unavailable"),
                            "{args:?}: {v}"
                        );
                        *counts.entry(code.to_owned()).or_insert(0usize) += 1;
                        if done.load(Ordering::Acquire) {
                            break;
                        }
                    }
                    eprintln!("restart window {args:?}: {counts:?}");
                    Ok(())
                }));
            }
            let result = (|| -> Result<()> {
                for cycle in 0..cycles {
                    if cycle > 0 {
                        (follower, lines) = following()?;
                    }
                    let before = record()?["instance"].clone();
                    let reply = profile(&["restart"], true)?;
                    let after = record()?;
                    ensure!(
                        reply["ready"] == true
                            && after["ready"] == true
                            && before != after["instance"],
                        "restart {cycle}"
                    );
                    ended(&mut follower)?;
                    let result: Value = serde_json::from_str(
                        &lines
                            .by_ref()
                            .last()
                            .context("missing replacement event")??,
                    )?;
                    ensure!(result["code"] == "instance_replaced", "{result}");
                }
                Ok(())
            })();
            done.store(true, Ordering::Release);
            for reader in readers {
                reader.join().unwrap()?;
            }
            result
        })?;
        eprintln!(
            "{cycles} restarts, {} concurrent commands under follow passed",
            rounds * 4
        );
        let (mut tail, _lines) = following()?;
        profile(&["stop"], true)?;
        ensure!(recovered.wait()?.success());
        drain.join().unwrap()?;
        ended(&mut tail)?;
        let mut failed = launch()?;
        fs::write(p.join("fail"), "")?;
        let failure = profile(&["restart"], false)?;
        ensure!(
            failure["code"] == "startup_failed"
                && failure["error"]
                    .as_str()
                    .unwrap()
                    .contains("authenticate readiness"),
            "{failure}"
        );
        ensure!(!failed.wait()?.success());
        fs::remove_file(p.join("fail"))?;
        fs::write(p.join("block-publication"), "")?;
        let result = profile(&["start"], false)?;
        fs::remove_file(p.join("block-publication"))?;
        fs::remove_dir(p.join("runtime/.supervisor.json"))?;
        fs::rename(
            p.join("runtime/previous"),
            p.join("runtime/.supervisor.json"),
        )?;
        ensure!(record()?["ready"] == false);
        ensure!(profile(&["status"], true)?["state"] == "ready");
        profile(&["stop"], true)?;
        ensure!(
            result["code"] == "startup_failed"
                && result["error"]
                    .as_str()
                    .unwrap()
                    .contains("publish readiness record"),
            "{result}"
        );
        Ok(())
    }
}
