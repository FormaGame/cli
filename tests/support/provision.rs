//! Real filesystem transactions require an ordinary operator account.
use anyhow::{Result, ensure};
use forma::server::deployment::{Inputs, Installer, Recipe, document, provision};
use serde_json::{Value, json};
use std::{fs, path::Path};

pub fn exercise(sdk: &Path, workspace: &Path) -> Result<()> {
    let base = sdk.join("fixtures/server/deployment");
    let read = |name: &str| document(&fs::read(base.join(format!("{name}.json")))?);
    let recipe = Recipe::local(&fs::read(base.join("recipe.json"))?)?;
    let defs = json!({"demo.voting":read("settings")?});
    let lock = fs::read(base.join("voting.lock"))?;
    let before = read("inventory")?;
    let doc = read("plan")?;
    let inputs = Inputs {
        inventory: &before,
        recipe: &recipe,
        definitions: &defs,
        lock: &lock,
        approved: doc["components"].as_array().unwrap(),
        available: 65536,
        profile_digest: doc["profileSha256"].as_str().unwrap(),
        import_digest: None,
    };
    struct Harness {
        healthy: bool,
        rollback: bool,
    }
    impl Installer for Harness {
        fn acquire(&mut self, _: &Value) -> Result<()> {
            Ok(())
        }
        fn verify(&mut self, _: &Value) -> Result<()> {
            Ok(())
        }
        fn stage(&mut self, _: &Value) -> Result<()> {
            Ok(())
        }
        fn activate(&mut self, _: &Value) -> Result<()> {
            Ok(())
        }
        fn health(&mut self, _: &Value) -> Result<()> {
            ensure!(self.healthy, "unavailable");
            Ok(())
        }
        fn discard(&mut self, _: &Value, restore: bool) -> Result<()> {
            assert!(restore);
            ensure!(self.rollback, "failed rollback");
            Ok(())
        }
    }
    let tmp = tempfile::tempdir_in(workspace)?;
    for (ok, restore, expected) in [
        (true, true, "unneeded"),
        (false, true, "restored"),
        (false, false, "failed"),
    ] {
        let root = tmp.path().join(expected);
        let mut backend = Harness {
            healthy: ok,
            rollback: restore,
        };
        let result = provision(&root, &doc, &inputs, &mut backend)?;
        assert_eq!(result["rollback"], expected);
        assert_eq!(root.join("pending.json").exists(), !restore);
        assert_eq!(root.join("inventory.json").exists(), ok);
        assert!(provision(&root, &doc, &inputs, &mut backend).is_err());
    }
    Ok(())
}
