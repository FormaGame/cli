use super::*;

#[test]
fn conformance() -> Result<()> {
    let Some(sdk) = std::env::var_os("FORMA_SDK_EXTRACTED").map(PathBuf::from) else {
        return Ok(());
    };
    let root = sdk.join("fixtures/server");
    let examples = object(&fs::read(root.join("control.json"))?)?;
    schema::check(&schema::DISCOVERY, &examples["discovery"], "discovery")?;
    for pair in examples["exchanges"].as_array().unwrap() {
        for k in ["request", "response"] {
            schema::check(&schema::CONTROL, &pair[k], k)?;
        }
    }
    for v in examples["errors"].as_array().unwrap() {
        schema::check(&schema::CONTROL, v, "error")?;
    }
    let bad = object(&fs::read(root.join("invalid.json"))?)?;
    for (name, rule) in [
        ("access", &schema::ACCESS),
        ("network", &schema::NETWORK),
        ("artifact", &schema::ARTIFACT),
        ("control", &schema::CONTROL),
        ("discovery", &schema::DISCOVERY),
        ("server", &schema::SERVER),
    ] {
        assert_eq!(
            fs::read(sdk.join(format!("schemas/server/{name}.schema.json")))?,
            fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join(format!("src/server/contract/{name}.schema.json"))
            )?
        );
        assert!(schema::check(rule, &bad[name], name).is_err(), "{name}");
    }
    for file in [
        "schemas/server/inventory.schema.json",
        "schemas/server/localDevelopment.schema.json",
        "schemas/server/moderation.schema.json",
        "schemas/server/plan.schema.json",
        "schemas/server/progress.schema.json",
        "schemas/server/providers.schema.json",
        "schemas/server/publisher.schema.json",
        "schemas/server/recipe.schema.json",
        "schemas/server/result.schema.json",
        "schemas/server/settings.schema.json",
        "schemas/server/content.schema.json",
        "schemas/security.schema.json",
        "fixtures/server/greybox/server.toml",
    ] {
        let path = Path::new(file);
        assert_eq!(
            fs::read(sdk.join(path))?,
            fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/server/contract")
                    .join(path.file_name().unwrap())
            )?
        );
    }
    let maintenance = object(&fs::read(root.join("maintenance.json"))?)?;
    schema::check(&schema::ACCESS, &maintenance["access"]["valid"], "access")?;
    for bad in maintenance["access"]["invalid"].as_array().unwrap() {
        assert!(schema::check(&schema::ACCESS, bad, "access").is_err());
    }
    let dir = root.join("artifact.json");
    let source = Source {
        directory: root,
        key: "GX9rI+FshTLGq8g4+s1ep4m+DHaykgM0A5v6iz02jWE=".into(),
        digest: crate::cache::digest(&fs::read(dir)?),
    };
    assert!(source.verified().is_err());
    Ok(())
}
#[cfg(unix)]
#[test]
fn profiles() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let m = Manager::at(temp.path().join("store"))?;
    let p = m.create(temp.path(), "greybox", 7777)?;
    assert!(m.create(temp.path(), "greybox", 7778).is_err());
    assert_eq!(m.profile(Some("greybox"))?.name(), "greybox");
    let original = fs::read_to_string(p.root.join("server.toml"))?;
    for (a, b) in [
        ("7777", "65536"),
        ("private", "public"),
        ("anyone", "whitelist"),
        ("queue = 0", "queue = -1"),
        ("reserved = 0", "reserved = 2"),
        ("name = \"Forma Greybox\"", "name = \"  \""),
        ("1\nprofile", "1\nschema=1\nprofile"),
        ("memory", "unknown"),
        ("retentionDays = 7", "retentionDays = 0"),
        ("maxPlayers = 1", "maxPlayers = 129"),
        ("Greybox\"", "Other\""),
        ("start = []", "start = [\"test.game\"]"),
    ] {
        fs::write(p.root.join("server.toml"), original.replace(a, b))?;
        assert!(p.validate().is_err(), "{a}");
    }
    fs::write(p.root.join("server.toml"), original)?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(p.root.join("data"), fs::Permissions::from_mode(0o755))?;
    assert!(p.validate().is_err());
    let Some(sdk) = std::env::var_os("FORMA_SDK_EXTRACTED").map(PathBuf::from) else {
        return Ok(());
    };
    let fixture = sdk.join("fixtures/server/two-player");
    let profile = m.create(temp.path(), "two-player", 7778)?;
    for entry in walkdir::WalkDir::new(&fixture).min_depth(1) {
        let item = entry?;
        let dest = profile.root.join(item.path().strip_prefix(&fixture)?);
        if item.file_type().is_dir() {
            dir(&dest)?
        } else {
            fs::copy(item.path(), dest)?;
        }
    }
    assert_eq!(profile.validate()?.order, ["demo.echo"]);
    assert_eq!(m.list()?, ["greybox", "two-player"]);
    for file in [
        "operator/config/demo.echo/server.json",
        "operator/selection.json",
        "experience/resources/demo.echo/server/main.lua",
        "operator/security.json",
        "experience/forma.lock",
        "experience/packages/echo/server/main.lua",
    ] {
        let path = profile.root.join(file);
        let bytes = fs::read(&path)?;
        fs::write(&path, b"modified")?;
        assert!(profile.validate().is_err());
        fs::write(path, bytes)?;
    }
    let extra = profile.root.join("operator/permissions.json");
    fs::write(&extra, "{}")?;
    assert!(profile.validate().is_err());
    fs::remove_file(extra)?;
    fs::rename(
        profile.root.join("experience/packages"),
        temp.path().join("saved"),
    )?;
    assert_eq!(profile.validate()?.order, ["demo.echo"]);
    let other = profile.root.join("experience/resources/demo.echo/other");
    fs::write(&other, "")?;
    assert!(profile.validate().is_err());
    fs::remove_file(other)?;
    fs::remove_file(
        profile
            .root
            .join("experience/resources/demo.echo/server/main.lua"),
    )?;
    assert!(profile.validate().is_err());
    Ok(())
}

#[test]
fn reject_malformed_or_unnegotiated_replies() {
    use std::io::{Cursor, Read, Write};
    struct Wire(Cursor<Vec<u8>>);
    impl Read for Wire {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(out)
        }
    }
    impl Write for Wire {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let id = "a".repeat(32);
    let call = |bytes| {
        control::exchange(
            Box::new(Wire(Cursor::new(bytes))),
            id.clone(),
            Operation::Readiness,
            Instant::now() + Duration::from_secs(1),
        )
    };
    let encode = |v: Value| {
        let bytes = serde_json::to_vec(&v).unwrap();
        [(bytes.len() as u32).to_le_bytes().as_slice(), &bytes].concat()
    };
    let hello = json!({"kind":"result","method":"hello","id":1,"v":1,"instance":id,"body":{"selected":1,"methods":["readiness"]}});
    let ready = json!({"kind":"result","method":"readiness","id":2,"v":1,"instance":id,"body":{"state":"ready","ready":true}});
    let frames = |a, b| [encode(a), encode(b)].concat();
    if let Some(root) = std::env::var_os("FORMA_SDK_EXTRACTED") {
        let doc = deployment::document(
            &fs::read(Path::new(&root).join("fixtures/server/admission.json")).unwrap(),
        )
        .unwrap();
        let cases = doc["independent"].as_array().unwrap();
        assert_eq!(cases.len(), 16);
        for pair in cases {
            // Each exchange here opens a fresh connection with hello=1, request=2.
            let mut pair = pair.clone();
            assert_eq!(pair["response"]["id"], pair["request"]["id"]);
            pair["response"]["id"] = json!(2);
            let req = &pair["request"];
            let check = |caps: Value, reply: Value| {
                control::exchange(
                    Box::new(Wire(Cursor::new(frames(caps, reply)))),
                    id.clone(),
                    Operation::Admission {
                        method: req["method"].as_str().unwrap().into(),
                        body: req["body"].clone(),
                    },
                    Instant::now() + Duration::from_secs(2),
                )
            };
            let caps = &doc["hello"]["response"];
            check(caps.clone(), pair["response"].clone())
                .unwrap_or_else(|e| panic!("{}: {e:#}", req["method"]));
            assert!(check(hello.clone(), pair["response"].clone()).is_err());
            let mut invalid = pair["response"].clone();
            invalid["body"]["generation"] = json!(-1);
            assert!(check(caps.clone(), invalid).is_err());
        }
    }
    assert!(call(frames(hello.clone(), ready.clone())).is_ok());
    for (field, v) in [
        ("instance", json!("b".repeat(32))),
        ("id", json!(1)),
        ("v", json!(2)),
        ("method", json!("status")),
        ("body", json!({"ready":true,"state":"starting"})),
        ("secret", json!("private")),
    ] {
        let mut altered = ready.clone();
        altered[field] = v;
        assert!(call(frames(hello.clone(), altered)).is_err());
    }
    let mut unsupported = hello.clone();
    unsupported["body"]["methods"] = json!(["status"]);
    assert!(call(frames(unsupported, ready)).is_err());
    for n in [0u32, 65537] {
        assert!(call(n.to_le_bytes().to_vec()).is_err());
    }
    let error = json!({"kind":"error","method":"readiness","id":2,"v":1,"instance":id,"code":"unauthorized"});
    let manage = |methods: Value, target: &str, reply: Value| {
        let mut capabilities = hello.clone();
        capabilities["body"]["methods"] = methods;
        control::exchange(
            Box::new(Wire(Cursor::new(frames(capabilities, reply)))),
            id.clone(),
            Operation::Manage(Action::Restart, target.into()),
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap_err()
    };
    let methods = json!(["resources.list", "resources.manage"]);
    let empty = json!({"kind":"result","method":"resources.list","id":2,"v":1,"instance":id,"body":{"resources":[]}});
    let missing = manage(methods.clone(), "demo.nobody", empty.clone());
    let rejection = missing.downcast_ref::<Rejection>().unwrap();
    assert_eq!(
        (&*rejection.method, &*rejection.code),
        ("resources.manage", "not_found")
    );
    let mut malformed = empty.clone();
    malformed["body"]["resources"] = json!([{}]);
    for err in [
        manage(methods.clone(), "demo.nobody", malformed),
        manage(methods.clone(), "bad id", empty.clone()),
        manage(json!(["resources.list"]), "demo.nobody", empty),
    ] {
        assert!(!err.is::<Rejection>());
    }
    let mut refusal = error.clone();
    refusal["method"] = json!("resources.list");
    assert_eq!(
        manage(methods, "demo.nobody", refusal)
            .downcast_ref::<Rejection>()
            .unwrap()
            .code,
        "unauthorized"
    );
    let denied = call(frames(hello, error)).unwrap_err();
    assert_eq!(
        denied.downcast_ref::<Rejection>().unwrap().code,
        "unauthorized"
    );
}

#[test]
fn signed_windows_identity_and_version() -> Result<()> {
    let Some(root) = std::env::var_os("FORMA_SDK_EXTRACTED").map(PathBuf::from) else {
        return Ok(());
    };
    let mut d = object(&fs::read(root.join("fixtures/server/artifact.json"))?)?;
    d["configuration"] = json!("Shipping");
    assert!(install::provenance(&d).is_err());
    d["entrypoint"] = json!("Forma/Binaries/Win64/FormaServer-Win64-Shipping-Cmd.exe");
    d["requiredFiles"][0]["path"] = d["entrypoint"].clone();
    schema::check(&schema::ARTIFACT, &d, "manifest")?;
    install::provenance(&d)?;
    let mut v = json!({"framework":d["framework"],"buildId":d["buildId"],"revision":d["revision"],"platform":d["platform"],"architecture":d["architecture"],"configuration":d["configuration"],"sdkFingerprint":d["fingerprint"],"engineRevision":d["engine"]["revision"],"engine":d["engine"]["version"],"engineChangelist":d["engine"]["changelist"],"program":d["entrypoint"],"programSha256":d["requiredFiles"][0]["sha256"],"uncommittedChanges":false});
    install::embedded(&d, &v)?;
    for k in v.as_object().unwrap().keys() {
        let mut bad = v.clone();
        bad[k] = Value::Null;
        assert!(install::embedded(&d, &bad).is_err(), "{k}");
    }
    d["provenance"] =
        json!({"channel":"engineering","state":"modified","patchSha256":"a".repeat(64)});
    schema::check(&schema::ARTIFACT, &d, "manifest")?;
    install::provenance(&d)?;
    assert!(install::embedded(&d, &v).is_err());
    v["uncommittedChanges"] = json!(true);
    install::embedded(&d, &v)?;
    d["provenance"]["channel"] = json!("production");
    assert!(schema::check(&schema::ARTIFACT, &d, "manifest").is_err());
    Ok(())
}
