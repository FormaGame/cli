use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

fn cli(root: &Path, cwd: &Path) -> Command {
    let mut cmd = Command::new(root.join(if cfg!(windows) { "forma.exe" } else { "forma" }));
    cmd.current_dir(cwd)
        .env("FORMA_DATA_DIR", root.join("data"))
        .env_remove("FORMA_LUAC")
        .env_remove("FORMA_CLIENT")
        .stdin(Stdio::null());
    cmd
}
fn run(root: &Path, cwd: &Path, args: &[&str]) -> String {
    let out = cli(root, cwd).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
#[test]
fn portable_offline_onboarding() {
    let Some(sdk) = std::env::var_os("FORMA_SDK_EXTRACTED") else {
        eprintln!("blocked: supply verified 01 extraction");
        return;
    };
    let sdk = Path::new(&sdk);
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Forma ë");
    let bundle = root.join("sdk/1.0.0");
    for file in walkdir::WalkDir::new(sdk) {
        let f = file.unwrap();
        let path = bundle.join(f.path().strip_prefix(sdk).unwrap());
        if f.file_type().is_dir() {
            fs::create_dir_all(path).unwrap()
        } else {
            fs::copy(f.path(), path).unwrap();
        }
    }
    let binary = Path::new(env!("CARGO_BIN_EXE_forma"));
    fs::copy(binary, root.join(binary.file_name().unwrap())).unwrap();
    assert!(run(&root, &root, &["sdk", "info", "--json"]).contains("\"available\""));
    assert!(run(&root, &root, &["sdk", "list"]).contains("available offline"));
    let mut first = cli(&root, &root)
        .args(["new", "my-game", "--offline"])
        .spawn()
        .unwrap();
    run(&root, &root, &["new", "second", "--offline"]);
    assert!(first.wait().unwrap().success());
    let game = root.join("my-game");
    for name in [
        "experience.toml",
        "packages/hello/package.toml",
        "packages/hello/client/main.lua",
    ] {
        assert_eq!(
            fs::read(game.join(name)).unwrap(),
            fs::read(sdk.join("examples/first-project").join(name)).unwrap()
        );
    }
    for name in [
        "forma.lock",
        "resources/demo.hello",
        ".forma/forma.lua",
        ".forma/forma.d.ts",
    ] {
        assert!(game.join(name).exists(), "{name}");
    }
    assert!(run(&root, &game, &["sdk", "info", "--json"]).contains("1.0.0"));
    assert!(run(&root, &game, &["doctor", "--json"]).contains("Developer session blocked"));
    run(&root, &game, &["dev", "--once", "--offline"]);
    let guard = fs::File::options()
        .write(true)
        .open(game.join(".forma/dev.guard"))
        .unwrap();
    guard.try_lock().unwrap();
    let out = cli(&root, &game).args(["dev", "--once"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("already running"));
    drop(guard);
    let lock = fs::read(game.join("forma.lock")).unwrap();
    fs::write(game.join("packages/hello/client/main.lua"), "local =").unwrap();
    assert!(
        !cli(&root, &game)
            .args(["dev", "--once"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(fs::read(game.join("forma.lock")).unwrap(), lock);
    fs::write(game.join(".forma-sdk-version"), "0.1.0").unwrap();
    let out = cli(&root, &game).args(["dev", "--once"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("Migrate"));
    fs::remove_file(game.join(".forma-sdk-version")).unwrap();
    let edit = game.join(".forma/forma.lua");
    fs::write(&edit, "custom").unwrap();
    assert!(
        !cli(&root, &game)
            .args(["sdk", "link"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(edit).unwrap(), "custom");

    fs::write(bundle.join("VERSION"), "broken").unwrap();
    let out = cli(&root, &root)
        .args(["sdk", "info", "--json"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["ok"],
        false
    );
    assert!(
        !cli(&root, &game)
            .args(["doctor", "--json"])
            .output()
            .unwrap()
            .status
            .success()
    );
}
