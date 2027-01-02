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
    run(&root, &game, &["build"]);
    assert!(game.join("dist/demo.hello-1.0.0.forma").exists());
    for name in ["minimal", "webui", "multiplayer", "greybox"] {
        run(
            &root,
            &root,
            &["new", name, "--template", name, "--offline"],
        );
        let project = root.join(name);
        run(&root, &project, &["check"]);
        run(&root, &project, &["install", "--frozen"]);
        run(&root, &project, &["dev", "--once"]);
        assert!(
            !cli(&root, &root)
                .args(["new", name, "--offline"])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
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
    for _ in 0..2 {
        let blocked = cli(&root, &game)
            .args(["dev", "--offline"])
            .output()
            .unwrap();
        assert!(!blocked.status.success());
        assert!(String::from_utf8_lossy(&blocked.stderr).contains("client register"));
    }
    let manifest = game.join("experience.toml");
    let original = fs::read(&manifest).unwrap();
    fs::write(
        &manifest,
        "schema = 1\n[dependencies]\n\"demo.missing\" = \"=9.0.0\"",
    )
    .unwrap();
    assert!(
        !cli(&root, &game)
            .args(["dev", "--once", "--offline"])
            .status()
            .unwrap()
            .success()
    );
    fs::write(manifest, original).unwrap();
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

    // The engineering copy survives kit removal. Corruption of the active
    // installation must still fail both sdk info and doctor.
    fs::rename(&bundle, root.join("unplugged")).unwrap();
    run(&root, &root, &["new", "unplugged-game", "--offline"]);
    if let Some(fixtures) = std::env::var_os("FORMA_SDK_FIXTURES") {
        let assets = root.join("sdk-assets/1.0.0");
        fs::create_dir_all(&assets).unwrap();
        for entry in fs::read_dir(fixtures).unwrap() {
            let f = entry.unwrap();
            fs::copy(f.path(), assets.join(f.file_name())).unwrap();
        }
        let cold = root.join("cold");
        let provision = || {
            cli(&root, &root)
                .env("FORMA_DATA_DIR", &cold)
                .args(["new", "assets-only", "--offline"])
                .output()
                .unwrap()
        };
        let sig = assets.join("manifest.sig");
        let bytes = fs::read(&sig).unwrap();
        fs::write(&sig, b"broken").unwrap();
        assert!(!provision().status.success());
        assert!(!root.join("assets-only").exists());
        fs::write(&sig, bytes).unwrap();
        fs::create_dir_all(cold.join("framework-1/engineering/.provision-interrupted")).unwrap();
        let done = provision();
        assert!(
            done.status.success(),
            "{}",
            String::from_utf8_lossy(&done.stderr)
        );
    }
    let store = root.join("data/framework-1");
    let config: serde_json::Value =
        serde_json::from_slice(&fs::read(store.join("sdks.json")).unwrap()).unwrap();
    let cached = Path::new(config["installations"]["1.0.0"].as_str().unwrap());
    assert!(cached.starts_with(store.canonicalize().unwrap().join("engineering")));
    fs::write(cached.join("VERSION"), "broken").unwrap();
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
    fs::rename(root.join("unplugged"), &bundle).unwrap();
    run(&root, &root, &["sdk", "repair", "--offline"]);
    run(&root, &root, &["new", "repaired", "--offline"]);
    assert!(
        fs::read_dir(store.join("engineering"))
            .unwrap()
            .flatten()
            .any(|d| fs::read(d.path().join("previous/VERSION"))
                .is_ok_and(|bytes| bytes == b"broken"))
    );
}

#[cfg(unix)]
#[path = "support/provision.rs"]
mod provision;

#[cfg(unix)]
#[test]
fn private_deployment_transactions() -> anyhow::Result<()> {
    if let Some(sdk) = std::env::var_os("FORMA_SDK_EXTRACTED") {
        provision::exercise(Path::new(&sdk), tempfile::tempdir()?.path())?;
    }
    Ok(())
}

#[cfg(unix)]
#[path = "support/official.rs"]
mod official;
#[cfg(unix)]
#[test]
fn official_deployments() -> anyhow::Result<()> {
    if let Some(root) = std::env::var_os("FORMA_PACKS") {
        official::exercise(Path::new(&root), tempfile::tempdir()?.path())?;
    }
    Ok(())
}
