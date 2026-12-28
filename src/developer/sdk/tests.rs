use super::*;
use github::{Response, Transport};
use serde_json::Value;
use std::{cell::Cell, collections::BTreeMap, fs};
const COMMIT: &str = "baf5a9396688270790a3391b02180eacd46c8233";
const PIN: Trust = Trust {
    fixtures: true,
    revoked: false,
};

#[derive(Default)]
struct Mock {
    releases: Vec<Value>,
    assets: BTreeMap<usize, Vec<u8>>,
    calls: Cell<usize>,
    zips: Cell<usize>,
}
impl Mock {
    fn add(&mut self, dir: &Path) {
        let m: Value =
            serde_json::from_slice(&fs::read(dir.join("manifest.json")).unwrap()).unwrap();
        let mut list = vec![];
        for item in fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            let name = item.file_name().into_string().unwrap();
            let body = fs::read(item.path()).unwrap();
            let id = self.assets.len() + 1;
            list.push(json!({"name":name,"size":body.len(),"id":id,"state":"uploaded"}));
            self.assets.insert(id, body);
        }
        self.releases.push(json!({"draft":false,"prerelease":m["channel"]=="candidate","tag_name":m["source"]["tag"],"assets":list}));
    }
}
impl Transport for Mock {
    fn get(&self, url: &str, limit: u64, asset: bool) -> Result<Response> {
        self.calls.set(self.calls.get() + 1);
        let body = if asset {
            let id = url.rsplit('/').next().unwrap().parse::<usize>()?;
            let bytes = self.assets[&id].clone();
            if bytes.starts_with(b"PK") {
                self.zips.set(self.zips.get() + 1);
            }
            bytes
        } else if url.contains("/commits/v") {
            json!({"sha":COMMIT}).to_string().into_bytes()
        } else {
            serde_json::to_vec(&self.releases)?
        };
        ensure!(body.len() as u64 <= limit, "exceeded limit");
        Ok(Response {
            body,
            link: String::new(),
        })
    }
}
fn stable() -> Selection<'static> {
    Selection {
        channel: Channel::Stable,
        exact: None,
        target: None,
        offline: false,
        repair: false,
    }
}
fn fixtures() -> Option<PathBuf> {
    let p = PathBuf::from(env::var_os("FORMA_SDK_FIXTURES")?);
    assert!(p.is_absolute() && p.join("index.json").exists());
    Some(p)
}
#[test]
fn distribution_vectors() -> Result<()> {
    let Some(root) = fixtures() else {
        return Ok(());
    };
    let index: BTreeMap<String, String> =
        serde_json::from_slice(&fs::read(root.join("index.json"))?)?;
    assert_eq!(index.len(), 18);
    for (case, outcome) in index {
        let tmp = tempfile::tempdir()?;
        let mut api = Mock::default();
        api.add(&root.join(&case));
        let mut store = Store::open(tmp.path().join("SDK dév"), PIN)?;
        let mut request = stable();
        if outcome == "opt-in" {
            assert!(store.install(&api, stable()).is_err());
            assert_eq!(api.zips.get(), 0);
            request.channel = Channel::Candidate;
        }
        let result = store.install(&api, request);
        if matches!(outcome.as_str(), "accept" | "opt-in") {
            let version = result.with_context(|| case.clone())?;
            let sdk = store.load(&version)?;
            assert_eq!(
                sdk.contract(),
                if case == "candidate" {
                    "0.2.0"
                } else {
                    "0.1.0"
                }
            );
            assert_eq!(
                version,
                match case.as_str() {
                    "stable" => "0.1.0",
                    "stable-patch" => "0.1.2",
                    "candidate" => "0.2.0-rc.1",
                    _ => panic!(),
                }
            );
            assert_eq!(store.config.selected.as_ref(), Some(&version));
            link(tmp.path(), &sdk)?;
            assert_eq!(
                fs::read(tmp.path().join(".forma/forma.lua"))?,
                fs::read(store.config.installations[&version].join("lua/library/forma.lua"))?
            );
            if case == "stable-patch" {
                let m = &store.config.official[&version].manifest;
                assert_eq!(m.compatibility.runtime, "^0.1.0");
                assert_eq!(m.archive.size, 18784);
                assert_eq!(
                    m.archive.sha256,
                    "f18f4e1e5b8d49cc8ee558c0b996a3499c0dabc068c964f2bee84d7099bc15f5"
                );
            }
        } else {
            let e = result.expect_err(&case);
            eprintln!("{case} rejected: {e:#}");
            assert!(store.config.selected.is_none() && !store.root.join("sdks.json").exists());
            assert!(!tmp.path().join("outside").exists());
            if matches!(
                case.as_str(),
                "unsupported" | "schema" | "cli" | "runtime" | "bad-signature"
            ) {
                assert_eq!(api.zips.get(), 0);
            }
        }
    }
    Ok(())
}
#[test]
fn offline_integrity_repair_and_selection() -> Result<()> {
    let Some(root) = fixtures() else {
        return Ok(());
    };
    let temp = tempfile::tempdir()?;
    let mut api = Mock::default();
    for case in ["stable", "candidate", "stable-patch"] {
        api.add(&root.join(case));
    }
    let mut s = Store::open(temp.path().into(), PIN)?;
    assert!(Store::open(temp.path().into(), PIN).is_err());
    assert_eq!(s.install(&api, stable())?, "0.1.2");
    let v = s.install(&api, stable())?;
    assert_eq!(api.zips.get(), 1);
    s.install(
        &api,
        Selection {
            channel: Channel::Candidate,
            ..stable()
        },
    )?;
    assert_eq!(s.config.selected.as_ref(), Some(&v));
    assert!(
        s.install(
            &api,
            Selection {
                exact: Some("0.1.8"),
                ..stable()
            }
        )
        .is_err()
    );
    assert!(
        s.install(
            &api,
            Selection {
                target: Some(&"0.2.0".parse()?),
                ..stable()
            }
        )
        .is_err()
    );
    let path = s.config.installations[&v].clone();
    let calls = api.calls.get();
    let offline = || Selection {
        offline: true,
        ..stable()
    };
    s.remove(&v)?;
    assert!(!path.exists());
    assert_eq!(s.install(&api, offline())?, v);
    fs::write(path.join("VERSION"), "oops")?;
    assert!(s.load(&v).is_err() && s.install(&api, offline()).is_err());
    s.install(
        &api,
        Selection {
            repair: true,
            exact: Some(&v),
            ..offline()
        },
    )?;
    assert_eq!(s.load(&v)?.contract(), "0.1.0");
    fs::remove_dir_all(&path)?;
    s.install(
        &api,
        Selection {
            repair: true,
            exact: Some(&v),
            ..offline()
        },
    )?;
    let cache = s.root.join("sdk-cache/stable/0.1.2/manifest.sig");
    fs::write(&cache, "bad")?;
    assert!(s.install(&api, offline()).is_err());
    assert_eq!(calls, api.calls.get());
    s.install(
        &api,
        Selection {
            repair: true,
            exact: Some(&v),
            ..stable()
        },
    )?;
    drop(s);
    assert!(
        Store::open(temp.path().into(), Trust::default())?
            .load(&v)
            .is_err()
    );
    assert!(
        Store::open(
            temp.path().into(),
            Trust {
                revoked: true,
                ..PIN
            }
        )?
        .load(&v)
        .is_err()
    );
    let mut s = Store::open(temp.path().into(), PIN)?;
    let mut older = Mock::default();
    older.add(&root.join("stable"));
    assert!(s.install(&older, stable()).is_err());
    assert_eq!(
        s.install(
            &older,
            Selection {
                exact: Some("0.1.0"),
                ..stable()
            }
        )?,
        "0.1.0"
    );
    Ok(())
}

#[test]
fn channels_and_strict_json() {
    for invalid in [
        "v0.1.0",
        "0.1.0+build",
        "0.2.0-rc.0",
        "0.2.0-rc.01",
        "0.2.0-pre.1",
        "0.2.0-dev.0",
    ] {
        assert!(manifest::release(invalid).is_err());
    }
    assert!(selection(Some(Channel::Stable), Some("0.2.0-rc.1")).is_err());
    assert!(
        manifest::release("0.2.0-rc.10").unwrap().0 > manifest::release("0.2.0-rc.2").unwrap().0
    );
    for bad in [
        r#"{"schema":1,"schema":2}"#,
        r#"{"api":[{"a":1,"\u0061":2}]}"#,
        "[]",
    ] {
        assert!(manifest::object(bad.as_bytes()).is_err());
    }
}
#[test]
fn legacy_registry_and_editor_ownership() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::write(
        root.join("sdks.json"),
        serde_json::to_vec(&json!({"selected":"0.1.0","installations":{"0.1.0":root}}))?,
    )?;
    let mut s = Store::open(root.into(), Trust::default())?;
    s.remove("0.1.0")?;
    assert!(root.join("sdks.json").exists());
    let sdk = Sdk {
        version: "0.1.0".into(),
        api: json!({"version":"0.1.0"}),
        annotations: b"---@meta\n".to_vec(),
        receipt: None,
    };
    fs::write(
        root.join(".luarc.json"),
        r#"{"format.enable":false,"workspace.library":["other"]}"#,
    )?;
    link(root, &sdk)?;
    link(root, &sdk)?;
    let cfg = manifest::object(&fs::read(root.join(".luarc.json"))?)?;
    assert_eq!(cfg["format.enable"], false);
    assert_eq!(
        cfg["workspace.library"],
        json!(["other", ".forma/forma.lua"])
    );
    fs::write(root.join(".forma/forma.lua"), "user content")?;
    assert!(link(root, &sdk).is_err());
    Ok(())
}

#[test]
fn signature_policy_and_manifest_types() -> Result<()> {
    let Some(root) = fixtures() else {
        return Ok(());
    };
    let signed = root.join("stable-patch");
    let bytes = fs::read(signed.join("manifest.json"))?;
    let sig = fs::read(signed.join("manifest.sig"))?;
    assert!(Trust::default().verify("0.1.2", &bytes, &sig).is_err());
    assert!(
        PIN.verify("0.1.2", &bytes[..bytes.len() - 1], &sig)
            .is_err()
    );
    assert!(PIN.verify("0.1.0", &bytes, &sig).is_err());
    for (field, value) in [
        ("extra", json!(0)),
        ("schema", json!(true)),
        ("schema", json!(1.0)),
        ("key_id", json!("a".repeat(64))),
        ("signature", json!("AA==")),
        ("algorithm", json!("ed25519")),
    ] {
        let mut envelope = manifest::object(&sig)?;
        envelope[field] = value;
        assert!(
            PIN.verify("0.1.2", &bytes, &serde_json::to_vec(&envelope)?)
                .is_err()
        );
    }
    for (field, value) in [
        ("schema", json!("1")),
        ("unknown", json!(null)),
        ("archive", json!(false)),
        ("version", json!(1)),
    ] {
        let mut m = manifest::object(&bytes)?;
        m[field] = value;
        assert!(serde_json::from_value::<manifest::Manifest>(m).is_err());
    }
    let mut m = PIN.verify("0.1.2", &bytes, &sig)?.manifest;
    let mut body = fs::read(signed.join(&m.archive.filename))?;
    for offset in [4, 6, 8, 10, 14, body.len() - 6] {
        body[offset] ^= 1;
        m.archive.sha256 = crate::cache::digest(&body);
        assert!(archive::unpack(&m, &body).is_err());
        body[offset] ^= 1;
    }
    Ok(())
}

#[test]
fn editor_failure_and_digest_conflict_preserve_selection() -> Result<()> {
    let Some(root) = fixtures() else {
        return Ok(());
    };
    let tmp = tempfile::tempdir()?;
    let project = tmp.path().join("project");
    fs::create_dir_all(project.join(".forma"))?;
    let mut api = Mock::default();
    api.add(&root.join("stable"));
    let mut s = Store::open(tmp.path().join("data"), PIN)?;
    let first = s.install(&api, stable())?;
    let old = fs::read(s.root.join("sdks.json"))?;
    api.add(&root.join("stable-patch"));
    s.editor = Some(project.clone());
    fs::write(project.join(".forma/forma.lua"), "user-owned")?;
    assert!(s.install(&api, stable()).is_err());
    assert_eq!(s.config.selected.as_ref(), Some(&first));
    assert!(!s.root.join("sdks/stable/0.1.2").exists());
    assert_eq!(old, fs::read(s.root.join("sdks.json"))?);
    fs::remove_file(project.join(".forma/forma.lua"))?;
    let v = s.install(&api, stable())?;
    assert!(editor::linked(&project, &s.load(&v)?));
    s.config.official.get_mut(&v).unwrap().manifest_sha256 = "a".repeat(64);
    assert!(s.install(&api, stable()).is_err());
    Ok(())
}
#[test]
fn corrupt_registry_is_preserved() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("sdks.json");
    fs::write(&path, "broken")?;
    assert!(Store::open(tmp.path().into(), Trust::default()).is_err());
    assert_eq!(fs::read(path)?, b"broken");
    Ok(())
}
