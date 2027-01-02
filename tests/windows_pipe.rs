#[cfg(windows)]
#[path = "support/official.rs"]
mod official;
#[cfg(windows)]
#[path = "support/provision.rs"]
mod provision;

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    if std::env::args().any(|a| a == "-FormaDev") {
        win::child()
    } else {
        win::parent()
    }
}

#[cfg(windows)]
mod win {
    use serde_json::{Value, json};
    use sha2::{Digest, Sha256};
    use std::{
        backtrace::Backtrace,
        env,
        fs::{self, OpenOptions},
        io::Write,
        path::{Path, PathBuf},
        process::Command,
        sync::{Mutex, OnceLock},
        time::Instant,
    };
    use windows_sys::Win32::{
        Foundation::*,
        Storage::FileSystem::*,
        System::{Console::*, IO::*},
    };

    static DIAG_LOG: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
    static START: OnceLock<Instant> = OnceLock::new();

    fn init_diag(log_path: Option<PathBuf>) {
        let _ = START.set(Instant::now());
        let cell = DIAG_LOG.get_or_init(|| Mutex::new(None));
        *cell.lock().unwrap() = log_path;
        std::panic::set_hook(Box::new(|info| {
            let bt = Backtrace::force_capture();
            log_line(&format!("PANIC: {info}\nBacktrace:\n{bt}"));
        }));
    }

    fn log_line(msg: &str) {
        let elapsed = START
            .get()
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        let line = format!("[+{elapsed:6.2}s] {msg}\n");
        let _ = std::io::stderr().write_all(line.as_bytes());
        let _ = std::io::stderr().flush();
        if let Some(cell) = DIAG_LOG.get()
            && let Ok(guard) = cell.lock()
            && let Some(path) = guard.as_ref()
            && let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path)
        {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }

    fn hash(path: &Path) -> String {
        let bytes = fs::read(path)
            .unwrap_or_else(|e| panic!("failed to read '{}' for SHA-256: {e}", path.display()));
        format!("{:x}", Sha256::digest(bytes))
    }

    fn run_cli(
        stage: &str,
        cwd: &Path,
        data: &Path,
        temp_dir: &Path,
        args: &[&std::ffi::OsStr],
    ) -> std::process::Output {
        let bin = Path::new(env!("CARGO_BIN_EXE_forma"));
        log_line(&format!(
            "{stage}: running '{}' in '{}' with {} args",
            bin.display(),
            cwd.display(),
            args.len()
        ));
        let mut cmd = Command::new(bin);
        cmd.current_dir(cwd)
            .env("FORMA_DATA_DIR", data)
            .env("TEMP", temp_dir)
            .env("TMP", temp_dir)
            .env("RUST_BACKTRACE", "1")
            .env_remove("FORMA_CLIENT")
            .args(args);
        let out = cmd
            .output()
            .unwrap_or_else(|e| panic!("{stage}: failed to spawn '{}': {e}", bin.display()));
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        log_line(&format!(
            "{stage}: exit={:?} stdout_len={} stderr_len={}",
            out.status.code(),
            out.stdout.len(),
            out.stderr.len()
        ));
        if !stdout.trim().is_empty() {
            log_line(&format!("{stage} stdout:\n{}", stdout.trim_end()));
        }
        if !stderr.trim().is_empty() {
            log_line(&format!("{stage} stderr:\n{}", stderr.trim_end()));
        }
        out
    }

    fn os(s: &str) -> &std::ffi::OsStr {
        std::ffi::OsStr::new(s)
    }

    pub fn parent() {
        let args: Vec<std::ffi::OsString> = env::args_os().skip(1).collect();
        let mut packs = None;
        let mut required = false;
        let mut sdk: Option<std::ffi::OsString> = None;
        let mut diag: Option<PathBuf> = None;
        let mut workspace: Option<PathBuf> = None;
        let mut i = 0;
        while i < args.len() {
            if args[i] == "--required" {
                required = true;
                sdk = args.get(i + 1).cloned();
                i += 2;
            } else if args[i] == "--packs" {
                packs = args.get(i + 1).map(PathBuf::from);
                i += 2;
            } else if args[i] == "--diag" {
                diag = args.get(i + 1).map(PathBuf::from);
                i += 2;
            } else if args[i] == "--workspace" {
                workspace = args.get(i + 1).map(PathBuf::from);
                i += 2;
            } else {
                i += 1;
            }
        }
        if !required {
            sdk = env::var_os("FORMA_SDK_EXTRACTED");
        }
        init_diag(diag);
        let Some(sdk) = sdk else {
            log_line("skipping windows_pipe: FORMA_SDK_EXTRACTED not set and --required absent");
            return;
        };
        let sdk_path = PathBuf::from(&sdk);

        log_line("Stage 2: Test workspace creation");
        let current_exe = env::current_exe().expect("stage 2: cannot determine current_exe");
        let forma_bin = Path::new(env!("CARGO_BIN_EXE_forma"));
        log_line(&format!(
            "Stage 2 context: cwd='{}' inherited_temp='{}' workspace={:?} current_exe='{}' forma_bin='{}' forma_bin_exists={}",
            env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|e| format!("<err: {e}>")),
            env::temp_dir().display(),
            workspace.as_ref().map(|p| p.display().to_string()),
            current_exe.display(),
            forma_bin.display(),
            forma_bin.is_file()
        ));
        let dir = if let Some(ws) = workspace.as_ref() {
            assert!(
                ws.is_absolute(),
                "stage 2: --workspace must be an absolute path, got '{}'",
                ws.display()
            );
            assert!(
                ws.is_dir(),
                "stage 2: workspace directory '{}' does not exist or is not accessible",
                ws.display()
            );
            let probe = ws.join(".write-probe");
            fs::write(&probe, b"ok").unwrap_or_else(|e| {
                panic!(
                    "stage 2: workspace directory '{}' is not writable: {e}",
                    ws.display()
                )
            });
            fs::remove_file(&probe).unwrap_or_else(|e| {
                panic!(
                    "stage 2: failed to clean up workspace write probe '{}': {e}",
                    probe.display()
                )
            });
            tempfile::tempdir_in(ws).unwrap_or_else(|e| {
                panic!(
                    "stage 2: failed to create temporary workspace in '{}': {e}",
                    ws.display()
                )
            })
        } else {
            tempfile::tempdir().expect("stage 2: failed to create temporary workspace")
        };
        let child_temp = dir.path().join("tmp");
        fs::create_dir_all(&child_temp).unwrap_or_else(|e| {
            panic!(
                "stage 2: failed to create isolated temp dir '{}': {e}",
                child_temp.display()
            )
        });
        log_line(&format!(
            "Stage 2 ok: workspace='{}' child_temp='{}'",
            dir.path().display(),
            child_temp.display()
        ));
        if required {
            if let Some(root) = packs {
                log_line("Stage 2: 09I recipes and in-place import");
                super::official::exercise(&root, dir.path()).expect("official recipes");
            }
            // This account must be unelevated for the production ACL checks.
            use forma::server::{Failure, Manager, Operation};
            use std::time::Duration;
            log_line("Stage 2: Private deployment commit, rollback and quarantine");
            super::provision::exercise(&sdk_path, dir.path())
                .expect("private deployment transactions");
            let manager = Manager::at(dir.path().join("servers")).unwrap();
            let profile = manager.create(dir.path(), "waiter", 7777).unwrap();
            let blocker =
                fs::File::create_new(profile.path().join("runtime/control.guard")).unwrap();
            blocker.try_lock().unwrap();
            let start = Instant::now();
            let cancel = || start.elapsed() >= Duration::from_millis(50);
            let err = manager
                .request_until(
                    &profile,
                    Operation::Status,
                    start + Duration::from_secs(5),
                    &cancel,
                )
                .unwrap_err();
            assert_eq!(err.downcast_ref::<Failure>(), Some(&Failure::Cancelled));
            let err = manager
                .request_until(
                    &profile,
                    Operation::Status,
                    Instant::now() + Duration::from_millis(50),
                    &|| false,
                )
                .unwrap_err();
            assert_eq!(err.downcast_ref::<Failure>(), Some(&Failure::Timeout));
            drop(blocker);
            assert_eq!(
                manager.request(&profile, Operation::Status).unwrap()["supervisor"],
                "inactive"
            );
            log_line("Stage 2: control guard cancellation, deadline and recovery passed");
        }
        let root = dir.path().join("Forma ë");
        let inner = root.join("Forma/Binaries/Win64/Forma.exe");
        fs::create_dir_all(inner.parent().unwrap())
            .unwrap_or_else(|e| panic!("stage 2: failed to create '{}': {e}", inner.display()));
        let data = root.join("data");
        let game = root.join("my-game");

        log_line("Stage 3: SDK directory access");
        let sdk_version_file = sdk_path.join("VERSION");
        assert!(
            sdk_path.is_dir(),
            "stage 3: SDK directory '{}' is not accessible",
            sdk_path.display()
        );
        let sdk_ver = fs::read_to_string(&sdk_version_file).unwrap_or_else(|e| {
            panic!(
                "stage 3: cannot read SDK VERSION at '{}': {e}",
                sdk_version_file.display()
            )
        });
        log_line(&format!(
            "Stage 3 ok: SDK '{}' VERSION='{}'",
            sdk_path.display(),
            sdk_ver.trim()
        ));

        log_line("Stage 4: SDK registration");
        let out = run_cli(
            "Stage 4 (sdk install)",
            &root,
            &data,
            &child_temp,
            &[os("sdk"), os("install"), os("--path"), sdk_path.as_os_str()],
        );
        assert!(
            out.status.success(),
            "stage 4: forma sdk install failed ({:?}): {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );

        log_line("Stage 5: Project creation");
        let out = run_cli(
            "Stage 5 (new my-game)",
            &root,
            &data,
            &child_temp,
            &[os("new"), os("my-game"), os("--offline")],
        );
        assert!(
            out.status.success(),
            "stage 5: forma new my-game --offline failed ({:?}): {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            game.join("forma.lock").is_file(),
            "stage 5: expected '{}' after forma new",
            game.join("forma.lock").display()
        );

        log_line("Stage 6: Executable validation");
        fs::copy(&current_exe, &inner).unwrap_or_else(|e| {
            panic!(
                "stage 6: failed to copy '{}' to '{}': {e}",
                current_exe.display(),
                inner.display()
            )
        });
        let outer = root.join("Forma.exe");
        fs::write(&outer, b"not an executable")
            .unwrap_or_else(|e| panic!("stage 6: failed to write '{}': {e}", outer.display()));
        let exe_hash = hash(&inner);
        log_line(&format!(
            "Stage 6 ok: inner='{}' sha256={exe_hash}",
            inner.display()
        ));

        log_line("Stage 7: Trusted client registration");
        let receipt_bytes = serde_json::to_vec_pretty(&json!({
            "schema": 1,
            "contract": "1.0.0",
            "fingerprint": "9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5",
            "role": "standalone",
            "platform": "windows",
            "build": "development",
            "program": "Forma.exe",
            "sha256": exe_hash,
            "ipc": [2]
        }))
        .expect("stage 7: failed to serialize test receipt");
        let receipt = dir.path().join("win-test-receipt.json");
        fs::write(&receipt, &receipt_bytes)
            .unwrap_or_else(|e| panic!("stage 7: failed to write '{}': {e}", receipt.display()));
        let receipt_sha = format!("{:x}", Sha256::digest(&receipt_bytes));
        let out = run_cli(
            "Stage 7 (client register)",
            &root,
            &data,
            &child_temp,
            &[
                os("client"),
                os("register"),
                outer.as_os_str(),
                os("--receipt"),
                receipt.as_os_str(),
                os("--receipt-sha256"),
                os(&receipt_sha),
                os("--id"),
                os("win-dev"),
            ],
        );
        assert!(
            out.status.success(),
            "stage 7: forma client register failed ({:?}): {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );

        let child_log = root.join("child-diag.log");
        for attempt in 1..=5 {
            fs::write(game.join(".test-scenario"), attempt.to_string()).unwrap();
            let _ = fs::remove_file(&child_log);
            if attempt == 1 {
                log_line(
                    "Stage 8-13: Client launch, named pipe, handle inheritance, handshake, inspect, shutdown (launch 1)",
                );
            } else {
                log_line("Stage 14: Second launch");
            }
            let out = run_cli(
                if attempt == 1 {
                    "Stage 8-13 (dev --once #1)"
                } else {
                    "Stage 14 (dev --once #2)"
                },
                &game,
                &data,
                &child_temp,
                &[os("dev"), os("--once"), os("--client"), outer.as_os_str()],
            );
            let child_trace = fs::read_to_string(&child_log).unwrap_or_default();
            if !child_trace.trim().is_empty() {
                log_line(&format!(
                    "Child process trace (launch {attempt}):\n{}",
                    child_trace.trim_end()
                ));
            } else {
                log_line(&format!(
                    "Child process trace (launch {attempt}): <no child-diag.log written>"
                ));
            }
            let err = String::from_utf8_lossy(&out.stderr);
            if err.contains("without elevation") && !required {
                log_line("blocked on elevated account; run as a standard user");
                return;
            }
            if attempt >= 4 {
                assert!(
                    !out.status.success(),
                    "unexpected success on launch {attempt}"
                );
                assert!(
                    err.contains(if attempt == 4 {
                        "0x00000017"
                    } else {
                        "without a shutdown notification"
                    }),
                    "{err}"
                );
                continue;
            }
            assert!(
                out.status.success(),
                "launch {attempt}: forma dev --once failed ({:?})\nstderr:\n{err}\nchild trace:\n{child_trace}",
                out.status.code()
            );
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                stdout.contains("Verified 1 active"),
                "launch {attempt}: expected 'Verified 1 active' in stdout:\n{stdout}\nchild trace:\n{child_trace}"
            );
        }

        log_line("Stage 15: Cleanup (dropping temporary workspace)");
        drop(dir);
        log_line("Stage 15 ok: all Windows inherited-pipe stages passed");
    }

    fn transfer(h: HANDLE, mut buf: &mut [u8], write: bool, label: &str) {
        while !buf.is_empty() {
            unsafe {
                let mut op = OVERLAPPED::default();
                let mut n = 0;
                let ok = if write {
                    WriteFile(h, buf.as_ptr(), buf.len() as _, &mut n, &mut op)
                } else {
                    ReadFile(h, buf.as_mut_ptr(), buf.len() as _, &mut n, &mut op)
                };
                if ok == 0 {
                    let err = GetLastError();
                    assert_eq!(
                        err,
                        ERROR_IO_PENDING,
                        "{label}: {} failed immediately with Win32 error {err}",
                        if write { "WriteFile" } else { "ReadFile" }
                    );
                    let wait_ok = GetOverlappedResult(h, &op, &mut n, 1);
                    assert_ne!(
                        wait_ok,
                        0,
                        "{label}: GetOverlappedResult failed with Win32 error {}",
                        GetLastError()
                    );
                }
                assert!(n > 0, "{label}: zero bytes transferred");
                buf = &mut buf[n as usize..];
            }
        }
    }

    pub fn child() {
        let cwd = env::current_dir().expect("child: cannot read current_dir");
        let child_log = cwd.parent().map(|p| p.join("child-diag.log"));
        init_diag(child_log);

        log_line(&format!(
            "Child stage 8: launched with cwd='{}'",
            cwd.display()
        ));
        let args: Vec<_> = env::args().skip(1).collect();
        let expected_args = [
            format!("-FormaExperience={}", cwd.display()),
            "-FormaDev".into(),
        ];
        assert_eq!(
            args, expected_args,
            "child stage 8: unexpected launch arguments"
        );

        log_line("Child stage 10: verifying inherited stdin pipe handle");
        let h = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        assert!(
            !h.is_null() && h != INVALID_HANDLE_VALUE,
            "child stage 10: invalid STD_INPUT_HANDLE (err={})",
            unsafe { GetLastError() }
        );
        let ftype = unsafe { GetFileType(h) };
        assert_eq!(
            ftype, FILE_TYPE_PIPE,
            "child stage 10: expected FILE_TYPE_PIPE ({FILE_TYPE_PIPE}), got {ftype}"
        );
        assert_ne!(
            unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) },
            0,
            "child stage 10: SetHandleInformation(HANDLE_FLAG_INHERIT=0) failed (err={})",
            unsafe { GetLastError() }
        );

        let lock = hash(Path::new("forma.lock"));
        let doc: toml::Value = toml::from_str(
            &fs::read_to_string("forma.lock").expect("child: cannot read forma.lock"),
        )
        .expect("child: invalid forma.lock TOML");
        let checksum = doc["package"][0]["checksum"]
            .as_str()
            .expect("child: missing package[0].checksum");

        for (i, (stage, req, resp, body)) in [
            (
                "Child stage 11 (session handshake)",
                "session.hello",
                "session.ready",
                json!({"selected":2,"contract":"1.0.0","lock":lock}),
            ),
            (
                "Child stage 12 (resource inspection)",
                "resource.inspect",
                "resource.inspected",
                json!({"resource":"demo.hello","generation":1,"checksum":checksum}),
            ),
            (
                "Child stage 13 (session shutdown)",
                "session.stop",
                "session.stopped",
                json!({}),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            log_line(&format!("{stage}: awaiting {req}"));
            let mut len = [0; 4];
            transfer(h, &mut len, false, stage);
            let frame_len = u32::from_le_bytes(len) as usize;
            let mut bytes = vec![0; frame_len];
            transfer(h, &mut bytes, false, stage);
            let frame: Value = serde_json::from_slice(&bytes)
                .unwrap_or_else(|e| panic!("{stage}: invalid JSON frame: {e}"));
            assert_eq!(
                frame["method"], req,
                "{stage}: expected method '{req}', got '{}'",
                frame["method"]
            );
            if i == 0 {
                assert_eq!(frame["body"]["lock"], lock, "{stage}: lock digest mismatch");
            }
            let scenario = fs::read_to_string(".test-scenario").unwrap();
            if i == 2 && scenario == "5" {
                return;
            }
            let (resp, body) = if i == 2 && matches!(scenario.as_str(), "3" | "4") {
                (
                    "session.failure",
                    json!({"code":"cancelled","message":"The game ends."}),
                )
            } else {
                (resp, body)
            };
            let mut b = serde_json::to_vec(
                &json!({"v":2,"session":frame["session"],"seq":i+1,"method":resp,"body":body}),
            )
            .expect("child: serialize response");
            transfer(h, &mut (b.len() as u32).to_le_bytes(), true, stage);
            transfer(h, &mut b, true, stage);
            log_line(&format!("{stage}: sent {resp}"));
            if i == 2 && scenario == "4" {
                std::process::exit(23)
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        log_line("Child stage 13 ok: clean exit");
    }
}
