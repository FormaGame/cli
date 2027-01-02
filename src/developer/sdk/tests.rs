use super::*;
use github::{Response, Transport};
use serde_json::Value;
use std::{cell::Cell, collections::BTreeMap, fs};
const COMMIT: &str = "428e49afaa91c4aca8e7aeafe2b2f513f767ea7c";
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
        let mut list = vec![];
        for item in fs::read_dir(dir).unwrap() {
            let item = item.unwrap();
            let name = item.file_name().into_string().unwrap();
            let body = fs::read(item.path()).unwrap();
            let id = self.assets.len() + 1;
            list.push(json!({"name":name,"size":body.len(),"id":id,"state":"uploaded"}));
            self.assets.insert(id, body);
        }
        self.releases
            .push(json!({"draft":false,"prerelease":false,"tag_name":"v1.0.0","assets":list}));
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

fn request(offline: bool, repair: bool) -> Selection<'static> {
    Selection {
        exact: Some(VERSION),
        target: None,
        offline,
        repair,
    }
}
#[test]
fn pinned_distribution() -> Result<()> {
    let Some(root) = env::var_os("FORMA_SDK_FIXTURES").map(PathBuf::from) else {
        return Ok(());
    };
    let mut api = Mock::default();
    api.add(&root);
    let temp = tempfile::tempdir()?;
    let mut s = Store::open(temp.path().join("data"), Trust::default())?;
    assert!(s.install(&api, request(false, false)).is_err());
    assert_eq!(api.zips.get(), 0);
    s.trust = PIN;
    let v = s.install(&api, request(false, false))?;
    assert_eq!(v, VERSION);
    let data = s.load(&v)?;
    let project = temp.path().join("game ë");
    fs::create_dir(&project)?;
    fs::write(
        project.join(".luarc.json"),
        r#"{"format.enable":false,"workspace.library":["other"]}"#,
    )?;
    link(&project, &data)?;
    assert!(editor::linked(&project, &data));
    assert_eq!(
        manifest::object(&fs::read(project.join(".luarc.json"))?)?["workspace.library"],
        json!(["other", ".forma/forma.lua"])
    );
    let count = api.calls.get();
    let dir = s.config.installations[&v].clone();
    for path in [
        "descriptors/server.json",
        "compatibility/server.json",
        "schemas/server/control.schema.json",
        "compatibility/fingerprint.sha256",
    ] {
        let path = dir.join(path);
        let original = fs::read(&path)?;
        fs::remove_file(&path)?;
        assert!(s.load(&v).is_err());
        fs::write(
            &path,
            b"ad046f15d70cdcfa1028c1be59e0c8ca17897354c8ab6a79292c47a3414921cc\n",
        )?;
        assert!(s.load(&v).is_err());
        fs::write(&path, original)?;
    }
    fs::write(dir.join("VERSION"), "corrupt")?;
    assert!(s.load(&v).is_err());
    s.install(&api, request(true, true))?;
    s.remove(&v)?;
    s.install(&api, request(true, false))?;
    assert_eq!(count, api.calls.get());
    fs::write(
        s.root.join("sdk-cache/stable/1.0.0/manifest.sig"),
        "corrupt",
    )?;
    assert!(s.install(&api, request(true, false)).is_err());
    assert_eq!(count, api.calls.get());
    s.install(&api, request(false, true))?;
    s.trust.revoked = true;
    assert!(s.load(&v).is_err());
    Ok(())
}
#[test]
fn malformed_and_untrusted_inputs() -> Result<()> {
    assert!(manifest::object(br#"{"a":1,"\u0061":2}"#).is_err());
    assert!(manifest::release("1.0.0-rc.1").is_err());
    let Some(root) = env::var_os("FORMA_SDK_FIXTURES").map(PathBuf::from) else {
        return Ok(());
    };
    let body = fs::read(root.join("manifest.json"))?;
    let sig = fs::read(root.join("manifest.sig"))?;
    assert!(PIN.verify(VERSION, &body[1..], &sig).is_err());
    let mut m = PIN.verify(VERSION, &body, &sig)?.manifest;
    assert!(m.compatible(None)?);
    assert!(!m.compatible(Some(&"2.0.0".parse()?))?);
    let mut data = fs::read(root.join(&m.archive.filename))?;
    for i in [4, 6, 8, 10, 14, 30, data.len() - 6] {
        data[i] ^= 1;
        m.archive.sha256 = crate::cache::digest(&data);
        assert!(archive::unpack(&m, &data).is_err());
        data[i] ^= 1;
    }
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
