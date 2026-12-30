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
    use std::{env, fs, path::Path, process::Command};
    use windows_sys::Win32::{
        Foundation::*,
        Storage::FileSystem::*,
        System::{Console::*, IO::*},
    };
    fn hash(path: &Path) -> String {
        format!("{:x}", Sha256::digest(fs::read(path).unwrap()))
    }
    pub fn parent() {
        let required = env::args().nth(1).as_deref() == Some("--required");
        let Some(sdk) = (if required {
            Some(env::args_os().nth(2).unwrap())
        } else {
            env::var_os("FORMA_SDK_EXTRACTED")
        }) else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Forma ë");
        let inner = root.join("Forma/Binaries/Win64/Forma.exe");
        fs::create_dir_all(inner.parent().unwrap()).unwrap();
        fs::copy(env::current_exe().unwrap(), &inner).unwrap();
        let outer = root.join("Forma.exe");
        fs::write(&outer, b"not an executable").unwrap();
        let data = root.join("data");
        let game = root.join("my-game");
        let cli = |cwd: &Path| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_forma"));
            cmd.current_dir(cwd)
                .env("FORMA_DATA_DIR", &data)
                .env_remove("FORMA_CLIENT");
            cmd
        };
        assert!(
            cli(&root)
                .args(["sdk", "install", "--path"])
                .arg(sdk)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            cli(&root)
                .args(["new", "my-game", "--offline"])
                .status()
                .unwrap()
                .success()
        );
        let exe_hash = hash(&inner);
        let receipt_bytes = serde_json::to_vec_pretty(&json!({
            "schema": 1,
            "contract": "1.0.0",
            "fingerprint": "ad046f15d70cdcfa1028c1be59e0c8ca17897354c8ab6a79292c47a3414921cc",
            "role": "standalone",
            "platform": "windows",
            "build": "development",
            "program": "Forma.exe",
            "sha256": exe_hash,
            "ipc": [2]
        }))
        .unwrap();
        let receipt = dir.path().join("win-test-receipt.json");
        fs::write(&receipt, &receipt_bytes).unwrap();
        let receipt_sha = format!("{:x}", Sha256::digest(&receipt_bytes));
        assert!(
            cli(&root)
                .args(["client", "register"])
                .arg(&outer)
                .arg("--receipt")
                .arg(&receipt)
                .args(["--receipt-sha256", &receipt_sha, "--id", "win-dev"])
                .status()
                .unwrap()
                .success()
        );
        for _ in 0..2 {
            let out = cli(&game)
                .args(["dev", "--once", "--client"])
                .arg(&outer)
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&out.stderr);
            if err.contains("without elevation") && !required {
                eprintln!("blocked on elevated account. Run as a standard user");
                return;
            }
            assert!(out.status.success(), "{err}");
            assert!(String::from_utf8_lossy(&out.stdout).contains("Verified 1 active"));
        }
    }
    fn transfer(h: HANDLE, mut buf: &mut [u8], write: bool) {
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
                    assert_eq!(GetLastError(), ERROR_IO_PENDING);
                    assert_ne!(GetOverlappedResult(h, &op, &mut n, 1), 0);
                }
                assert!(n > 0);
                buf = &mut buf[n as usize..];
            }
        }
    }
    pub fn child() {
        let cwd = env::current_dir().unwrap();
        let args: Vec<_> = env::args().skip(1).collect();
        assert_eq!(
            args,
            [
                format!("-FormaExperience={}", cwd.display()),
                "-FormaDev".into()
            ]
        );
        let h = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        assert_ne!(
            unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) },
            0
        );
        let lock = hash(Path::new("forma.lock"));
        let doc: toml::Value = toml::from_str(&fs::read_to_string("forma.lock").unwrap()).unwrap();
        let checksum = doc["package"][0]["checksum"].as_str().unwrap();
        for (i, (req, resp, body)) in [
            (
                "session.hello",
                "session.ready",
                json!({"selected":2,"contract":"1.0.0","lock":lock}),
            ),
            (
                "resource.inspect",
                "resource.inspected",
                json!({"resource":"demo.hello","generation":1,"checksum":checksum}),
            ),
            ("session.stop", "session.stopped", json!({})),
        ]
        .into_iter()
        .enumerate()
        {
            let mut len = [0; 4];
            transfer(h, &mut len, false);
            let mut bytes = vec![0; u32::from_le_bytes(len) as usize];
            transfer(h, &mut bytes, false);
            let frame: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(frame["method"], req);
            if i == 0 {
                assert_eq!(frame["body"]["lock"], lock);
            }
            let mut b = serde_json::to_vec(
                &json!({"v":2,"session":frame["session"],"seq":i+1,"method":resp,"body":body}),
            )
            .unwrap();
            transfer(h, &mut (b.len() as u32).to_le_bytes(), true);
            transfer(h, &mut b, true);
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
}
