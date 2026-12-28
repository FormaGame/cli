use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
    thread::sleep,
    time::Duration,
};

fn cli(root: &Path, cwd: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_forma"));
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
fn onboard(live: bool) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Forma Dév");
    fs::create_dir(&root).unwrap();
    let game = root.join("my-game");
    assert!(
        !cli(&root, &root)
            .args(["new", "my-game", "--non-interactive"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!game.exists());
    if live {
        assert!(run(&root, &root, &["sdk", "install"]).contains("0.1.2"));
        let registry = fs::read(root.join("data/sdks.json")).unwrap();
        run(&root, &root, &["sdk", "list"]);
        let info = run(&root, &root, &["sdk", "info", "--json"]);
        let info: serde_json::Value = serde_json::from_str(&info).unwrap();
        assert_eq!(info["sdk"]["contract"], "0.1.0");
        assert_eq!(info["sdk"]["verified"], true);
        run(&root, &root, &["sdk", "install"]);
        run(&root, &root, &["sdk", "install", "--offline"]);
        assert_eq!(registry, fs::read(root.join("data/sdks.json")).unwrap());
    } else {
        // Exercise the same binary on offline CI without putting a test key into it.
        let local = root.join("checkout");
        fs::create_dir_all(local.join("schemas")).unwrap();
        fs::create_dir_all(local.join("lua/library")).unwrap();
        fs::write(local.join("VERSION"), "0.1.0\n").unwrap();
        fs::write(local.join("schemas/api.json"),r#"{"version":"0.1.0","lua":"5.4","namespaces":{"Log":[{"name":"Info"}],"Commands":[{"name":"Register"}],"Resources":[{"name":"Get"}]}}"#).unwrap();
        fs::write(local.join("lua/library/forma.lua"), "---@meta\n").unwrap();
        run(&root, &root, &["sdk", "install", "--path", "checkout"]);
    }
    run(&root, &root, &["doctor"]);
    run(&root, &root, &["new", "my-game"]);
    assert!(
        !cli(&root, &root)
            .args(["new", "my-game"])
            .output()
            .unwrap()
            .status
            .success()
    );
    for file in [
        "experience.toml",
        "forma.lock",
        "packages/hello/package.toml",
        ".forma/forma.lua",
        ".luarc.json",
    ] {
        assert!(game.join(file).is_file());
    }
    let main = game.join("packages/hello/client/main.lua");
    let installed = game.join("resources/demo.hello/client/main.lua");
    assert_eq!(fs::read(&main).unwrap(), fs::read(&installed).unwrap());
    assert!(
        fs::read_to_string(&main)
            .unwrap()
            .contains("Hello from Forma!")
    );
    assert!(!game.join("resources/demo.hello/.forma").exists());
    run(&root, &game, &["check"]);
    fs::remove_file(game.join(".forma/forma.lua")).unwrap();
    let exe = root.join(format!("Test Client{}", std::env::consts::EXE_SUFFIX));
    let src = root.join("client.rs");
    fs::write(
        &src,
        r#"fn main(){
 let args=std::env::args().skip(1).collect::<Vec<_>>();
 assert_eq!(args.len(),1);
 assert_eq!(args[0],format!("-FormaExperience={}",std::env::current_dir().unwrap().display()));
 std::fs::write("received",args[0].as_bytes()).unwrap();
 }"#,
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .arg(src)
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    run(
        &root,
        &root,
        &["config", "set", "client", exe.to_str().unwrap()],
    );
    let mut child = cli(&root, &game)
        .arg("dev")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if game.join("received").exists() {
            break;
        }
        sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    child.wait().unwrap();
    assert!(game.join("received").exists() && game.join(".forma/forma.lua").exists());
    fs::write(main, "-- edited\n").unwrap();
    run(&root, &game, &["dev", "--once"]);
    assert_eq!(fs::read(installed).unwrap(), b"-- edited\n");
}
#[test]
fn starter_and_client() {
    onboard(false)
}
#[test]
#[ignore = "requires live GitHub SDK release v0.1.2"]
fn clean_machine_live() {
    onboard(true)
}
#[test]
fn conflicting_options_fail_without_installing() {
    let dir = tempfile::tempdir().unwrap();
    for args in [
        &["install", "--path", ".", "--channel", "stable"][..],
        &["install", "--path", ".", "--version", "0.1.2"],
        &["install", "--version", "0.2.0-rc.1", "--channel", "stable"],
        &["list", "--available", "--offline"],
        &["install", "--offline"],
    ] {
        assert!(
            !cli(dir.path(), dir.path())
                .arg("sdk")
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert!(!dir.path().join("data/sdks.json").exists());
}
