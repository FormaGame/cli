use forma::archive::Project;
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command};

pub fn build(root: &Path) {
    for (name, scripts, files) in [
        (
            "game",
            r#"client = ["client/main.lua"]
server = ["server/main.lua"]
shared = ["shared/common.lua"]
[distribution]
client = ["ui/index.html"]
[dependencies]
"studio.base" = "^1.0""#,
            vec![
                ("client/main.lua", "-- client only"),
                ("server/main.lua", "-- server only"),
                ("server/config.toml", "region = \"private-test-region\""),
                ("shared/common.lua", "-- shared"),
                ("ui/index.html", "<main>Local test</main>"),
            ],
        ),
        (
            "base",
            r#"shared = ["shared/main.lua"]"#,
            vec![("shared/main.lua", "-- base")],
        ),
    ] {
        let src = root.join(name);
        for (path, data) in files {
            let file = src.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, data).unwrap();
        }
        fs::write(
            src.join("package.toml"),
            format!(
                r#"schema = 1
# Internal notes must stay in the full archive.
[package]
id = "studio.{name}"
name = "{name}"
version = "1.0.0"
type = "resource"
[scripts]
{scripts}
"#
            ),
        )
        .unwrap();
        Project::load(&src).unwrap().build_split(&src).unwrap();
    }
}

// Only public data survives this function. The private key is never available
// to the mock HTTP service, and each test gets a distinct authority.
pub fn sign(root: &Path) {
    let secret = tempfile::tempdir().unwrap();
    let keys = secret.path().join("keys");
    let cli = || Command::new(env!("CARGO_BIN_EXE_forma"));
    assert!(
        cli()
            .arg("keygen")
            .arg(&keys)
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::create_dir(root.join("trust")).unwrap();
    fs::copy(keys.join("signing.pub"), root.join("trust/studio.pub")).unwrap();
    let mut releases = serde_json::Map::new();
    for name in ["base", "game"] {
        for suffix in ["", "-client", "-server"] {
            let file = format!("studio.{name}-1.0.0{suffix}.forma");
            let path = root.join(name).join("dist").join(&file);
            let data = fs::read(&path).unwrap();
            assert!(
                cli()
                    .arg("sign")
                    .arg(&path)
                    .arg("--key")
                    .arg(keys.join("signing.key"))
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            let sig = fs::read(path.with_extension("forma.sig")).unwrap();
            releases.insert(
                file,
                serde_json::json!({
                    "size":data.len(),"sha256":format!("{:x}",Sha256::digest(&data)),
                    "signature":serde_json::from_slice::<serde_json::Value>(&sig).unwrap()
                }),
            );
        }
    }
    fs::write(
        root.join("approved.json"),
        serde_json::to_vec(&releases).unwrap(),
    )
    .unwrap();
}
