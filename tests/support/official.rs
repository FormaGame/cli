use forma::server::{Manager, provisioning::Catalog};
use serde_json::json;
use std::path::Path;
pub fn exercise(root: &Path, workspace: &Path) -> anyhow::Result<()> {
    let cat = Catalog::open(root)?;
    let tmp = tempfile::tempdir_in(workspace)?;
    let m = Manager::at(tmp.path().join("store"))?;
    let other = Manager::at(tmp.path().join("second"))?;
    assert_eq!(cat.packages().as_array().unwrap().len(), 2);
    assert!(
        cat.resolve_packages(
            &std::collections::BTreeMap::from([("demo.voting".into(), "99.0.0".into())]),
            &json!({})
        )
        .is_err()
    );
    let base = cat.prepare("forma.base", &json!({}))?;
    assert!(
        m.create_prepared(tmp.path(), "cancelled", 7777, &base, &|| true, &mut |_| {})
            .is_err()
    );
    assert!(!tmp.path().join("cancelled").exists());
    let first = m.create_prepared(tmp.path(), "guarded", 7777, &base, &|| false, &mut |_| {})?;
    let request = forma::server::provisioning::Create {
        parent: tmp.path(),
        name: "guarded",
        port: 7777,
        plan: &base,
        source: None,
    };
    assert_eq!(
        m.preview_creation(&request, false)?["compatibilityFailures"],
        json!(["profile_exists", "missing_server"])
    );
    let held = std::fs::File::create(first.path().join("runtime/supervisor.lock"))?;
    held.try_lock()?;
    assert!(other.preview_import(first.path()).is_err());
    drop(held);
    let before = other.preview_import(first.path())?;
    first.edit(
        before["profileSha256"].as_str().unwrap(),
        &json!({"port":7799}),
    )?;
    assert!(
        other
            .import_profile(first.path(), before["profileSha256"].as_str().unwrap())
            .is_err()
    );
    assert!(other.list()?.is_empty());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(tmp.path(), first.path().join("data/link"))?;
        assert!(other.preview_import(first.path()).is_err());
    }
    for id in ["forma.base", "forma.empty", "forma.voting"] {
        let plan = cat.prepare(id, &json!({}))?;
        let p = m.create_prepared(
            tmp.path(),
            id.split('.').next_back().unwrap(),
            7777,
            &plan,
            &|| false,
            &mut |_| {},
        )?;
        let info = p.packages()?;
        assert_eq!(
            info["packages"].as_array().unwrap().len(),
            usize::from(id != "forma.base")
        );
        if id == "forma.empty" {
            std::fs::remove_dir_all(p.path().join("experience/resources"))?;
            assert_eq!(other.preview_import(p.path())?["installed"], false);
            assert!(!p.path().join("experience/resources").exists());
        }
        let preview = other.preview_import(p.path())?;
        let imported =
            other.import_profile(p.path(), preview["profileSha256"].as_str().unwrap())?;
        assert_eq!(imported.path(), p.path());
        if id == "forma.empty" {
            assert_eq!(imported.packages()?["installed"], true);
        }
        assert!(other.preview_import(p.path()).is_err());
        if id == "forma.voting" {
            let patch = json!({"identity":{"mode":"verified","provider":"example"},"admission":{"decisionSeconds":42,"graceSeconds":20,"maintenance":true},"logging":{"retentionDays":12}});
            let hash = p.edit(preview["profileSha256"].as_str().unwrap(), &patch)?;
            assert!(
                p.edit(&hash, &json!({"admission":{"decisionSeconds":-1}}))
                    .is_err()
            );
            assert_eq!(p.packages()?["profileSha256"], hash);
            let hash = p.edit(&hash, &json!({"port":7778}))?;
            let config = p.validate()?.config;
            for key in ["identity", "admission", "logging"] {
                for (k, v) in patch[key].as_object().unwrap() {
                    assert_eq!(config[key][k], *v);
                }
            }
            let ledger = p.path().join("data/moderation.json");
            std::fs::write(&ledger, b"untouched")?;
            assert!(
                cat.settings_plan(&p, "demo.voting", &json!({"voting.question":false}))
                    .is_err()
            );
            let updated =
                cat.settings_plan(&p, "demo.voting", &json!({"voting.question":"Next?"}))?;
            let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                p.deploy(&hash, &updated, &|| false, &mut |v| {
                    assert_ne!(v["phase"], "activate", "simulate interrupted deployment")
                })
            }));
            assert!(crashed.is_err());
            assert!(p.packages().is_err());
            p.recover_deployment()?;
            assert_eq!(p.packages()?["profileSha256"], hash);
            let stop = std::cell::Cell::new(false);
            assert!(
                p.deploy(&hash, &updated, &|| stop.get(), &mut |v| stop
                    .set(v["phase"] == "commit"))
                    .is_err()
            );
            assert!(stop.get());
            assert_eq!(p.packages()?["profileSha256"], hash);
            let result = p.deploy(&hash, &updated, &|| false, &mut |_| {})?;
            assert!(p.deploy(&hash, &updated, &|| false, &mut |_| {}).is_err());
            let cfg = p.validate()?.config;
            assert_eq!(cfg["admission"], config["admission"]);
            assert_eq!(cfg["identity"], config["identity"]);
            assert_eq!(std::fs::read(&ledger)?, b"untouched");
            let remove = cat.resolve_packages(&Default::default(), &json!({}))?;
            p.deploy(
                result["profileSha256"].as_str().unwrap(),
                &remove,
                &|| false,
                &mut |_| {},
            )?;
            assert_eq!(p.packages()?["packages"], json!([]));
        }
    }
    use forma::server::provisioning::ApprovedSource;
    struct Stream(&'static [u8]);
    impl ApprovedSource for Stream {
        fn open(&self, _: &str) -> anyhow::Result<Box<dyn std::io::Read + '_>> {
            Ok(Box::new(self.0))
        }
    }
    use sha2::Digest;
    let sha = format!("{:x}", sha2::Sha256::digest(b"content"));
    let fetch = |stream: &Stream, size| m.acquire(stream, &sha, size, &|| false, &mut |_| {});
    assert!(fetch(&Stream(b"co"), 7).is_err());
    assert!(fetch(&Stream(b"corrupt"), 7).is_err());
    assert!(fetch(&Stream(b"content"), u64::MAX).is_err());
    let good = fetch(&Stream(b"content"), 7)?;
    assert_eq!(fetch(&Stream(b""), 7)?, good);
    std::fs::write(good, b"corrupt")?;
    assert!(fetch(&Stream(b"content"), 7).is_err());
    Ok(())
}
