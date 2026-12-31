//! Only this standalone component-test binary can act as the synthetic server.
#[cfg(not(unix))]
fn main() {}
#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    if std::env::args()
        .nth(1)
        .is_some_and(|arg| arg == "/Game/Maps/Greybox")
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
    const FP: &str = "564489a17cad90f1f59978e1a40e1c1a15e5aead4dee22193f558353aa549565";
    fn sha(data: &[u8]) -> String {
        format!("{:x}", Sha256::digest(data))
    }
    pub fn peer() -> Result<()> {
        let profile = env::current_dir()?;
        ensure!(
            env::args()
                .any(|a| a == format!("-FormaOperator={}", profile.join("operator").display()))
        );
        ensure!(env::var_os("FAKE_SECRET").is_none());
        if profile.join("fail").exists() {
            return Ok(());
        }
        if profile.join("stall").exists() {
            std::thread::sleep(Duration::from_secs(10));
            return Ok(());
        }
        let pid = std::process::id();
        let instance = format!("{pid:032x}");
        let path = profile.join("runtime").join(&instance);
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let mut file = tempfile::NamedTempFile::new_in("runtime")?;
        serde_json::to_writer(
            &mut file,
            &json!({"schema":1,"buildId":"test.peer","profile":"local","framework":"1.0.0","protocols":[1],"fingerprint":FP,"pid":pid,"instance":instance,"endpoint":instance}),
        )?;
        file.persist("runtime/local.json")?;
        let mut started = false;
        for stream in listener.incoming() {
            let mut s = stream?;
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
                let body = match method {
                    "hello" => {
                        ensure!(req["body"]["fingerprint"] == FP);
                        json!({"selected":1,"methods":["status","logs.read","readiness","shutdown","restart","resources.list","resources.manage"]})
                    }
                    "status" => {
                        json!({"state":"ready","players":0,"capacity":1,"maintenance":false})
                    }
                    "readiness" if !started => {
                        started = true;
                        json!({"state":"starting","ready":false})
                    }
                    "readiness" => json!({"state":"ready","ready":true}),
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
                        json!({"changed":true,"generation":8})
                    }
                    "shutdown" | "restart" => json!({"state":"draining"}),
                    _ => unreachable!(),
                };
                let reply = serde_json::to_vec(
                    &json!({"body":body,"kind":"result","id":id,"method":method,"instance":instance,"v":1}),
                )?;
                s.write_all(&(reply.len() as u32).to_le_bytes())?;
                s.write_all(&reply)?;
                if matches!(method, "shutdown" | "restart") {
                    fs::remove_file(path)?;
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
        let mut zip = zip::ZipWriter::new(fs::File::create(root.join("server.zip"))?);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let exe = fs::read(env::current_exe()?)?;
        zip.start_file("bin/peer", opts)?;
        zip.write_all(&exe)?;
        zip.start_file("bin/data", opts)?;
        zip.write_all(b"foo")?;
        zip.finish()?;
        let bytes = fs::read(root.join("server.zip"))?;
        let mut doc = json!({"schema":1,"kind":"forma-server","framework":"1.0.0","fingerprint":FP,"buildId":"test.peer","revision":"1".repeat(40),"configuration":"Development",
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
            fs::write(root.join("artifact.json"), &raw)?;
            fs::write(
                root.join("artifact.sig"),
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
                    ".",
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
        fs::write(root.join("artifact.sig"), "{}")?;
        apply(&pin, false)?;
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
        let next = sign(&doc)?;
        fs::write(root.join("server.zip"), "truncated")?;
        apply(&next, false)?;
        ensure!(run(&["install"], true)?["manifestSha256"] == pin);
        fs::write(root.join("server.zip"), &bytes)?;
        run(
            &[
                "update",
                "--check",
                "--artifact",
                ".",
                "--public-key",
                &STANDARD.encode(public),
                "--manifest-sha256",
                &next,
            ],
            true,
        )?;
        ensure!(run(&["install"], true)?["manifestSha256"] == pin);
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
            profile(&["start", "--timeout", "1"], false)?;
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
        let discovery = p.join("runtime/local.json");
        let bytes = fs::read(&discovery)?;
        let mut spoof: Value = serde_json::from_slice(&bytes)?;
        spoof["pid"] = json!(std::process::id());
        fs::write(&discovery, serde_json::to_vec(&spoof)?)?;
        profile(&["stop"], false)?;
        fs::write(&discovery, bytes)?;
        profile(&["logs"], true)?;
        for action in ["start", "stop", "restart", "ensure", "reload"] {
            ensure!(profile(&["resources", action, "demo.echo"], true)?["generation"] == 8);
        }
        profile(&["resources", "refresh"], true)?;
        run(
            &[
                "update",
                "--artifact",
                ".",
                "--public-key",
                &STANDARD.encode(public),
                "--manifest-sha256",
                &next,
            ],
            true,
        )?;
        let record = || -> Result<Value> {
            Ok(serde_json::from_slice(&fs::read(
                p.join("runtime/supervisor.json"),
            )?)?)
        };
        ensure!(record()?["digest"] == pin);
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
        Ok(())
    }
}
