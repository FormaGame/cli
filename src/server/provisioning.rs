//! Local operator operations for the CLI and an embedded Manager.
//! No shell, global working directory changes, or external CLI required.
use super::*;
use crate::{archive::Project, cache::digest, resolver::Lock};
use deployment::{Recipe, encoded, profile_digest};
use std::collections::BTreeMap;
use toml_edit::{DocumentMut, value};

pub(super) fn recovered(p: &Profile) -> Result<()> {
    ensure!(
        !store::safe(&p.root.join(".deployment.json"))?,
        "interrupted profile edit. Run server recover before starting"
    );
    Ok(())
}
pub(super) fn offline(p: &Profile) -> Result<(File, File)> {
    let rt = p.root.join("runtime");
    dir(&rt)?;
    let supervisor = guard(&rt.join("supervisor.lock")).context(Failure::Busy)?;
    let control = control_lock(
        &rt,
        Budget {
            end: Instant::now() + Duration::from_secs(5),
            cancel: &|| false,
        },
    )?;
    ensure!(
        !runtime::leased(p)?,
        "stop native instance before changing profile"
    );
    Ok((supervisor, control))
}

fn check_tree(root: &Path) -> Result<()> {
    for entry in walkdir::WalkDir::new(root).follow_root_links(false) {
        let e = entry?;
        ensure!(store::safe(e.path())?, "linked profile entry");
        if e.file_type().is_dir() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let m = e.metadata()?;
                ensure!(
                    m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0,
                    "untrusted profile directory"
                );
            }
            #[cfg(windows)]
            platform::private(e.path())?;
        } else {
            profile::protected(e.path())?;
        }
    }
    Ok(())
}
fn document(path: &Path) -> Result<DocumentMut> {
    std::str::from_utf8(&data(&path.join("server.toml"), 1 << 20)?)?
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid profile TOML"))
}
fn lock(p: &Profile) -> Result<Lock> {
    let bytes = data(&p.root.join("experience/forma.lock"), 1 << 20)?;
    let l: Lock = toml::from_str(std::str::from_utf8(&bytes)?)?;
    l.validate()?;
    Ok(l)
}
impl Profile {
    /// Installed metadata, independent of the live resources control method.
    pub fn packages(&self) -> Result<Value> {
        recovered(self)?;
        let checked = self.read_only()?;
        let packages = if checked.config["experience"] == "none" {
            json!([])
        } else {
            json!(lock(self)?.package)
        };
        Ok(
            json!({"profile":self.name(),"profileSha256":profile_digest(self)?,"packages":packages,"startOrder":checked.order,"installed":self.root.join("experience/resources").is_dir()}),
        )
    }
}
impl Manager {
    /// Preview is read-only. Registration never copies a live profile.
    pub fn preview_import(&self, path: &Path) -> Result<Value> {
        let p = Profile::open(path)?;
        ensure!(
            !p.root.starts_with(&self.root) && !self.root.starts_with(&p.root),
            "profile overlaps installation"
        );
        ensure!(
            !store::safe(&self.index(p.name()))?,
            "profile already registered"
        );
        ensure!(
            !runtime::leased(&p)? && !runtime::supervised(&p)?,
            "stop the server before importing"
        );
        check_tree(&p.root)?;

        let mut info = p.packages()?;
        info["path"] = json!(p.path());
        info["fingerprint"] = json!(FINGERPRINT);
        info["registration"] = json!("in-place");
        Ok(info)
    }
    pub fn import_profile(&self, path: &Path, approved: &str) -> Result<Profile> {
        let _registry = guard(&self.root.join("profiles.guard"))?;
        let p = Profile::open(path)?;
        let preview = self.preview_import(path)?;
        ensure!(
            preview["profileSha256"] == approved && preview["path"] == json!(p.path()),
            "import preview changed"
        );
        let _locks = offline(&p)?;
        ensure!(!runtime::leased(&p)?, Failure::Busy);
        ensure!(
            profile_digest(&p)? == approved,
            "profile changed during import"
        );
        // Materialize source-only imports from their exact verified lock.
        // Never overwrite an existing installed tree, even a broken one.
        let exp = p.root.join("experience");
        let resources = exp.join("resources");
        let mut installed = None;
        if preview["installed"] == false && preview["packages"] != json!([]) {
            let temp = tempfile::tempdir_in(&exp)?;
            let stage = temp.path().join("resources");
            dir(&stage)?;
            for pin in lock(&p)?.package {
                let origin = crate::local::package_origin(&pin.origin)?;
                let project = Project::load(&entry(&exp, &origin)?)?;
                ensure!(
                    project.checksum()? == pin.checksum,
                    "source package changed"
                );
                project.stage(&stage.join(&pin.id))?;
            }
            ensure!(
                !store::safe(&resources)? && !runtime::leased(&p)?,
                "import target changed"
            );
            fs::rename(&stage, &resources)?;
            installed = Some(temp);
        }
        let commit = (|| -> Result<()> {
            ensure!(
                !runtime::leased(&p)? && profile_digest(&p)? == approved,
                "profile changed during registration"
            );
            let target = self.index(p.name());
            ensure!(!store::safe(&target)?, "profile already registered");
            store::atomic(&target, &serde_json::to_vec(p.path())?)
        })();
        if let Err(error) = commit {
            if let Some(temp) = installed {
                fs::rename(&resources, temp.path().join("resources"))?;
            }
            return Err(error);
        }
        Ok(p)
    }
}

/// Reviewed 09I index. The independently pinned index binds recipes, exact
/// package archives and settings. Operator policies have separate pins.
pub const PACKS_INDEX: &str = "ca342b84c5dae16c652f930afe860d3cabe030297895da4fcc971314b3b28d4e";

pub struct Catalog {
    root: PathBuf,
    index: Value,
}
pub struct Prepared {
    recipe: Recipe,
    config: Value,
    definitions: Value,
    objects: BTreeMap<String, Project>,
    files: BTreeMap<String, Vec<u8>>,
    lock: Vec<u8>,
    review: Value,
}
fn entry(base: &Path, name: &str) -> Result<PathBuf> {
    crate::manifest::safe_path(name)?;
    let mut path = base.to_owned();
    for part in name.split('/') {
        path.push(part);
        ensure!(store::safe(&path)?, "missing approved asset {name}");
    }
    Ok(path)
}
fn read_pin(base: &Path, name: &str, expected: &str) -> Result<Vec<u8>> {
    let raw = data(&entry(base, name)?, 4 << 20)?;
    ensure!(
        digest(&raw) == expected,
        "asset integrity failure for {name}"
    );
    Ok(raw)
}
impl Catalog {
    pub fn open(root: &Path) -> Result<Self> {
        ensure!(
            store::safe(root)? && root.is_dir(),
            "missing 09I Packs directory. Provide --packs or install packs beside forma"
        );
        let root = root.canonicalize()?;
        let index = object(&read_pin(&root, "recipes/index.json", PACKS_INDEX)?)?;
        ensure!(
            index["framework"] == VERSION && index["fingerprint"] == FINGERPRINT,
            "catalog incompatible"
        );
        Ok(Self { root, index })
    }
    pub fn recipes(&self) -> &Value {
        &self.index["recipes"]
    }
    pub fn settings_schema(&self, id: &str) -> Result<Value> {
        let spec = self
            .recipes()
            .as_array()
            .unwrap()
            .iter()
            .find_map(|r| r["settings"].get(id))
            .context("no approved settings schema")?;
        object(&read_pin(
            &self.root,
            spec["path"].as_str().unwrap(),
            spec["sha256"].as_str().unwrap(),
        )?)
    }
    /// Overrides are package ID -> dotted field -> typed value. Never echo values in a plan.
    pub fn prepare(&self, id: &str, overrides: &Value) -> Result<Prepared> {
        let spec = self
            .recipes()
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .context("unknown approved recipe")?;
        let raw = read_pin(
            &self.root,
            spec["recipePath"].as_str().unwrap(),
            spec["recipeSha256"].as_str().unwrap(),
        )?;
        let recipe = Recipe::local(&raw)?;
        let config = object(&raw)?;
        ensure!(
            config["id"] == id
                && config["map"] == "/Game/Maps/Greybox"
                && config["server"]["visibility"] == "private",
            "incompatible recipe"
        );
        let mut definitions = json!({});
        let mut objects = BTreeMap::new();
        let mut files = BTreeMap::new();
        for row in config["packages"].as_array().unwrap() {
            let pkg = row["id"].as_str().unwrap();
            let source = match pkg {
                "forma.empty" => "packages/forma.empty",
                "demo.voting" => "fixtures/voting/experience/packages/voting",
                _ => bail!("unapproved package"),
            };
            let project = Project::load(&entry(&self.root, source)?)?;
            ensure!(
                project.checksum()? == row["checksum"],
                "package checksum mismatch for {pkg}"
            );
            objects.insert(pkg.to_owned(), project);
            if row.get("settingsSha256").is_some() {
                let def = self.settings_schema(pkg)?;
                let mut layers = vec![];
                if let Some(defaults) = config["defaults"].get(pkg) {
                    layers.push(defaults);
                }
                if let Some(changes) = overrides.get(pkg) {
                    layers.push(changes);
                }
                let (rules, out) = deployment::settings(&def, &layers, &[], true)?;
                files.insert(format!("config/{pkg}/rules.json"), encoded(&rules)?);
                for layer in ["defaults", "server"] {
                    if let Some(v) = out.get(layer) {
                        files.insert(format!("config/{pkg}/{layer}.json"), encoded(v)?);
                    }
                }
                definitions[pkg] = def;
            }
        }
        ensure!(
            overrides
                .as_object()
                .context("expected package settings")?
                .keys()
                .all(|k| definitions.get(k).is_some()),
            "settings supplied for unknown package"
        );
        let lock = recipe.lock(&[], &definitions)?;
        ensure!(digest(&lock) == spec["lockSha256"], "incompatible lock");
        if let Some(path) = spec["lockPath"].as_str() {
            ensure!(
                read_pin(&self.root, path, spec["lockSha256"].as_str().unwrap())? == lock,
                "recipe lock changed"
            );
        }
        for &(path, pin) in policy_files(id) {
            files.insert(
                path.rsplit('/').next().unwrap().to_owned(),
                read_pin(&self.root, path, pin)?,
            );
        }
        let pins: BTreeMap<_, _> = files.iter().map(|(k, v)| (k, digest(v))).collect();
        // Review only field names. Server-only settings should not reach logs.
        let changes: BTreeMap<_, _> = overrides
            .as_object()
            .unwrap()
            .iter()
            .map(|(pkg, values)| (pkg, values.as_object().unwrap().keys().collect::<Vec<_>>()))
            .collect();
        let review = json!({
            "configurationChanges":changes, "recipe":id, "recipeSha256":spec["recipeSha256"],
            "fingerprint":FINGERPRINT, "permissions":config["requirements"]["capabilities"],
            "dependencies":spec["dependencies"], "lockSha256":spec["lockSha256"],
            "serverDefaults":config["server"], "files":["server.toml","operator","experience"],
            "operatorPins":pins, "settings":spec["configurationFields"], "restartRequired":true,
            "reloadSupported":false, "downloadBytes":0, "freeBytes":config["requirements"]["freeBytes"],
            "components":["server","manager"], "compatibilityFailures":[]
        });
        Ok(Prepared {
            recipe,
            config,
            definitions,
            objects,
            files,
            lock,
            review,
        })
    }
}
fn policy_files(id: &str) -> &'static [(&'static str, &'static str)] {
    match id {
        "forma.empty" => &[
            (
                "recipes/forma.empty/operator/access.json",
                "6625e5bc7b9d2717ae6017a415569f6f46ae88cb80091478ed6caeb2f71b0b10",
            ),
            (
                "recipes/forma.empty/operator/network.json",
                "6e1c1b58785969f50f6021f6afce5bf39bcc6b03e012950e25275340f91074e7",
            ),
            (
                "recipes/forma.empty/operator/security.json",
                "fa3f5ec390b50ef974cf80e5d5f2aad2c1cab76058b7ae713f6dd3a2e7c2e550",
            ),
        ],
        "forma.voting" => &[
            (
                "fixtures/voting/operator/access.json",
                "84f1b6d29f32df6016085c1ad9c074bf961bd7a5b10dbb17570b93e030a68307",
            ),
            (
                "fixtures/voting/operator/network.json",
                "bf7dc0a25343cc7e896f9ae128ec1750394a78068b4e5d3f2caf7b97cda32964",
            ),
            (
                "fixtures/voting/operator/security.json",
                "e40f5f5f7d5a82035b96fb5c007c80ef683bcbdb6e7b489b680cacd62b7f1033",
            ),
        ],
        _ => &[],
    }
}
impl Prepared {
    pub fn preview(&self) -> &Value {
        &self.review
    }
    fn write(&self, root: &Path, mut doc: DocumentMut, defaults: bool) -> Result<()> {
        if defaults {
            for key in ["maxPlayers", "tickHz"] {
                doc[key] = value(self.config["server"][key].as_i64().unwrap());
            }
            doc["name"] = value(self.config["name"].as_str().unwrap());
        }
        doc["experience"] = value(if self.lock.is_empty() {
            "none"
        } else {
            "experience"
        });
        let mut start = toml_edit::Array::new();
        for id in self.config["required"].as_array().unwrap() {
            start.push(id.as_str().unwrap());
        }
        doc["resources"]["start"] = value(start);
        doc["resources"]["lockSha256"] = value(if self.lock.is_empty() {
            "none".into()
        } else {
            digest(&self.lock)
        });
        let operator = root.join("operator");
        dir(&operator)?;
        doc["operator"]
            .as_table_like_mut()
            .context("operator table required")?
            .remove("files");
        for key in ["access", "network", "security"] {
            doc["operator"][key] = value(digest(&[]));
        }
        for (name, bytes) in &self.files {
            let path = operator.join(name);
            if name.starts_with("config/") {
                dir(&operator.join("config"))?;
                dir(path.parent().unwrap())?;
                doc["operator"]["files"][name] = value(digest(bytes));
            } else {
                doc["operator"][name.trim_end_matches(".json")] = value(digest(bytes));
            }
            store::atomic(&path, bytes)?;
        }
        let exp = root.join("experience");
        if let Some(staged) = self
            .recipe
            .stage(root, &[], &self.definitions, &self.objects)?
        {
            dir(&exp)?;
            for name in ["packages", "resources", "experience.toml", "forma.lock"] {
                fs::rename(staged.path().join(name), exp.join(name))?;
            }
        } else {
            dir(&exp)?;
        }
        store::atomic(&root.join("server.toml"), doc.to_string().as_bytes())?;
        Profile::open(root)?.validate()?;
        Ok(())
    }
}
impl Manager {
    pub fn create_prepared(
        &self,
        parent: &Path,
        name: &str,
        port: u16,
        plan: &Prepared,
        cancel: &dyn Fn() -> bool,
        progress: &mut dyn FnMut(Value),
    ) -> Result<Profile> {
        progress(json!({"phase":"validate"}));
        ensure!(!cancel(), Failure::Cancelled);
        ensure!(
            storage(parent)? >= plan.review["freeBytes"].as_u64().unwrap(),
            "insufficient deployment space"
        );
        self.create_with(parent, name, port, |root| {
            progress(json!({"phase":"stage"}));
            plan.write(root, document(root)?, true)?;
            progress(json!({"phase":"commit"}));
            ensure!(!cancel(), Failure::Cancelled);
            Ok(())
        })
    }
}

fn backup_root(p: &Profile) -> Result<PathBuf> {
    let base = p.root.join("backups");
    dir(&base)?;
    let nonce = ring::rand::generate::<[u8; 16]>(&ring::rand::SystemRandom::new())
        .map_err(|_| anyhow::anyhow!("randomness unavailable"))?
        .expose();
    let root = base.join(format!("deploy-{}", digest(&nonce)));
    ensure!(!store::safe(&root)?, "backup collision");
    dir(&root)?;
    platform::private(&root)?;
    Ok(root)
}
fn restore(p: &Profile, backup: &Path, marker: &Value) -> Result<()> {
    ensure!(
        backup.parent() == Some(p.root.join("backups").as_path()) && store::safe(backup)?,
        "unsafe rollback location"
    );
    platform::private(backup)?;
    let old = backup.join("previous");
    let failed = backup.join("rejected");
    dir(&failed)?;
    ensure!(store::safe(&old)?, "missing rollback data");
    for name in ["experience", "operator", "server.toml"] {
        let current = p.root.join(name);
        let original = old.join(name);
        let existed = marker["present"][name]
            .as_bool()
            .context("invalid journal")?;
        if store::safe(&original)? || !existed {
            if store::safe(&current)? {
                fs::rename(&current, failed.join(name))?;
            }
            if existed {
                fs::rename(&original, &current)?;
            }
        }
    }
    ensure!(
        profile_digest(p)? == marker["before"],
        "rollback verification failed"
    );
    fs::remove_file(p.root.join(".deployment.json"))?;
    Ok(())
}
impl Profile {
    /// Typed TOML is validated before atomic publication. Omitted fields,
    /// unknown-to-the-editor optional settings and comments survive intact.
    pub fn edit(&self, expected: &str, patch: &Value) -> Result<String> {
        let _locks = offline(self)?;
        ensure!(!runtime::leased(self)?, Failure::Busy);
        recovered(self)?;
        ensure!(profile_digest(self)? == expected, "profile conflict");
        let mut doc = document(&self.root)?;
        fn merge(table: &mut dyn toml_edit::TableLike, changes: &Value) -> Result<()> {
            for (key, v) in changes.as_object().context("expected object patch")? {
                if v.is_object() {
                    if !table.contains_key(key) {
                        table.insert(key, toml_edit::Item::Table(toml_edit::Table::new()));
                    }
                    merge(
                        table
                            .get_mut(key)
                            .and_then(|v| v.as_table_like_mut())
                            .context("expected table")?,
                        v,
                    )?;
                } else {
                    let item = match v {
                        Value::Bool(b) => value(*b),
                        Value::String(s) => value(s.as_str()),
                        Value::Number(n) => value(n.as_i64().context("expected integer")?),
                        Value::Array(a) => {
                            let mut items = toml_edit::Array::new();
                            for k in a {
                                items.push(k.as_str().context("expected string list")?);
                            }
                            value(items)
                        }
                        _ => bail!("unsupported profile edit"),
                    };
                    table.insert(key, item);
                }
            }
            Ok(())
        }
        ensure!(
            patch
                .as_object()
                .context("expected profile patch")?
                .keys()
                .all(|k| !matches!(
                    k.as_str(),
                    "profile" | "schema" | "experience" | "operator" | "resources"
                )),
            "use package deployment to change bindings"
        );
        merge(doc.as_table_mut(), patch)?;
        let bytes = doc.to_string().into_bytes();
        self.validate_inner(false, Some(&bytes))?;
        let file = self.root.join("server.toml");
        let original = data(&file, 1 << 20)?;
        store::atomic(&backup_root(self)?.join("server.toml"), &original)?;
        ensure!(
            profile_digest(self)? == expected,
            "profile changed during edit"
        );
        ensure!(!runtime::leased(self)?, Failure::Busy);
        store::atomic(&file, &bytes)?;
        profile_digest(self).or_else(|e| {
            store::atomic(&file, &original)?;
            Err(e)
        })
    }
    pub fn recover_deployment(&self) -> Result<()> {
        let _locks = offline(self)?;
        ensure!(!runtime::leased(self)?, Failure::Busy);
        let marker = object(&data(&self.root.join(".deployment.json"), 4096)?)?;
        let name = marker["backup"]
            .as_str()
            .context("missing backup identity")?;
        ensure!(
            name.starts_with("deploy-")
                && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
            "invalid backup"
        );
        let base = self.root.join("backups");
        ensure!(store::safe(&base)?, "missing backups");
        restore(self, &base.join(name), &marker)
    }
    /// Replace only approved package bindings and policy. Keep the exact
    /// identity, admission, shutdown and other owner settings, plus all data.
    pub fn deploy(
        &self,
        expected: &str,
        plan: &Prepared,
        cancel: &dyn Fn() -> bool,
        progress: &mut dyn FnMut(Value),
    ) -> Result<Value> {
        let _locks = offline(self)?;
        ensure!(!runtime::leased(self)?, Failure::Busy);
        recovered(self)?;
        ensure!(profile_digest(self)? == expected, "profile conflict");
        ensure!(!cancel(), Failure::Cancelled);
        ensure!(
            storage(&self.root)? >= plan.review["freeBytes"].as_u64().unwrap(),
            "insufficient deployment space"
        );
        let temp = tempfile::tempdir_in(self.root.parent().context("profile parent")?)?;
        let staged = temp.path().join(self.name());
        dir(&staged)?;
        progress(json!({"phase":"stage"}));
        plan.write(&staged, document(&self.root)?, false)?;
        let after = profile_digest(&Profile::open(&staged)?)?;
        ensure!(!cancel(), Failure::Cancelled);
        let backup = backup_root(self)?;
        let old = backup.join("previous");
        dir(&old)?;
        let mut marker = json!({"before":expected,"after":after,"backup":backup.file_name().unwrap().to_str().unwrap(),"present":{}});
        let names = ["server.toml", "experience", "operator"];
        for name in names {
            marker["present"][name] = json!(store::safe(&self.root.join(name))?);
        }
        ensure!(
            profile_digest(self)? == expected,
            "profile changed during staging"
        );
        let journal = self.root.join(".deployment.json");
        store::atomic(&journal, &encoded(&marker)?)?;
        let result = (|| -> Result<()> {
            for name in names {
                if marker["present"][name] == true {
                    fs::rename(self.root.join(name), old.join(name))?;
                }
            }
            ensure!(!runtime::leased(self)?, Failure::Busy);
            progress(json!({"phase":"activate"}));
            for name in ["experience", "operator", "server.toml"] {
                ensure!(!cancel(), Failure::Cancelled);
                fs::rename(staged.join(name), self.root.join(name))?;
            }
            ensure!(profile_digest(self)? == after, "activation changed");
            progress(json!({"phase":"commit"}));
            ensure!(!cancel(), Failure::Cancelled);
            fs::remove_file(&journal)?;
            Ok(())
        })();
        if let Err(error) = result {
            restore(self, &backup, &marker).context("incomplete rollback. Run server recover")?;
            return Err(error.context("previous profile restored"));
        }
        Ok(json!({"profileSha256":after,"restartRequired":true,"backup":marker["backup"]}))
    }
}

impl Catalog {
    /// Resolve an exact desired package set against approved complete stacks.
    /// There is no implicit package removal or invented cross-recipe policy.
    pub fn packages(&self) -> Value {
        Value::Array(
            self.recipes()
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|v| v["dependencies"].as_array().unwrap().iter().cloned())
                .collect(),
        )
    }
    pub fn resolve_packages(
        &self,
        desired: &BTreeMap<String, String>,
        changes: &Value,
    ) -> Result<Prepared> {
        let recipe=self.recipes().as_array().unwrap().iter().find(|spec|{
            let packages=spec["dependencies"].as_array().unwrap();
            packages.len()==desired.len() && packages.iter().all(|p|desired.get(p["id"].as_str().unwrap()).is_some_and(|v|p["version"]==*v))
        }).context("dependency conflict: no approved recipe for this exact set of packages and versions")?;
        self.prepare(recipe["id"].as_str().unwrap(), changes)
    }
    /// Keep existing public and server overrides in memory. Never return
    /// their values from preview. Only identical reviewed policy may be reused.
    pub fn settings_plan(&self, p: &Profile, id: &str, patch: &Value) -> Result<Prepared> {
        let schema = self.settings_schema(id)?;
        let installed = lock(p)?;
        let pins = installed
            .package
            .iter()
            .map(|pin| (pin.id.clone(), pin.version.clone()))
            .collect();
        let current = p.read_only()?;
        let mut overrides = json!({});
        for name in ["defaults", "server"] {
            let file = format!("config/{id}/{name}.json");
            if let Some(pin) = current.config["operator"]["files"].get(&file) {
                let layer = object(&read_pin(
                    &p.root.join("operator"),
                    &file,
                    pin.as_str().unwrap(),
                )?)?;
                for f in schema["fields"].as_array().unwrap() {
                    let key = f["key"].as_str().unwrap();
                    if let Some(v) = key.split('.').try_fold(&layer["values"], |v, k| v.get(k)) {
                        overrides[id][key] = v.clone();
                    }
                }
            }
        }
        for (k, v) in patch.as_object().context("expected settings patch")? {
            overrides[id][k] = v.clone();
        }
        let plan = self.resolve_packages(&pins, &overrides)?;
        ensure!(
            digest(&plan.lock) == current.config["resources"]["lockSha256"]
                && plan.config["required"] == current.config["resources"]["start"],
            "package upgrade requires explicit review"
        );
        for name in ["security", "access", "network"] {
            ensure!(
                current.config["operator"][name] == digest(&plan.files[&format!("{name}.json")]),
                "custom policy requires explicit review"
            );
        }
        ensure!(
            current.config["operator"]["files"]
                .as_object()
                .is_some_and(|files| files.len() + 3 == plan.files.len()
                    && files.iter().all(|(k, pin)| plan
                        .files
                        .get(k)
                        .is_some_and(|bytes| (k.starts_with(&format!("config/{id}/"))
                            && (k.ends_with("/defaults.json") || k.ends_with("/server.json")))
                            || *pin == digest(bytes)))),
            "custom settings require explicit review"
        );
        Ok(plan)
    }
}

/// Installer-supplied trust roots. Never derive these from an untrusted
/// server, recipe or project. The root is retained for offline repair.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub root: PathBuf,
    pub inventory_sha256: String,
    pub server_public_key: String,
}
impl Bundle {
    fn components(&self) -> Result<Value> {
        ensure!(
            self.root.is_absolute() && store::safe(&self.root)?,
            "invalid bundle root"
        );
        platform::private(&self.root)?;
        let doc = object(&read_pin(
            &self.root,
            "inventory.json",
            &self.inventory_sha256,
        )?)?;
        deployment::inventory(&doc)?;
        let platform = if cfg!(windows) {
            "Win64"
        } else if cfg!(target_os = "macos") {
            "Mac"
        } else {
            "Linux"
        };
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            std::env::consts::ARCH
        };
        let mut components = json!({});
        for c in doc["components"].as_array().unwrap() {
            ensure!(
                c["channel"] == "engineering"
                    && c["platform"] == platform
                    && c["architecture"] == arch,
                "incompatible component target or distribution channel"
            );
            components[c["kind"].as_str().unwrap()] = c.clone();
        }
        Ok(components)
    }
    pub fn server(&self) -> Result<Source> {
        let doc = self.components()?;
        let row = &doc["server"];
        let source = Source {
            directory: entry(&self.root, "server")?,
            key: self.server_public_key.clone(),
            digest: row["manifestSha256"]
                .as_str()
                .context("missing server component")?
                .into(),
        };
        let signed = source.verified()?.doc;
        ensure!(
            row["buildId"] == signed["buildId"] && row["sha256"] == signed["sha256"],
            "server inventory mismatch"
        );
        Ok(source)
    }
    pub fn manager(&self) -> Result<PathBuf> {
        let components = self.components()?;
        let row = &components["manager"];
        let mut claim = row.clone();
        claim
            .as_object_mut()
            .context("missing Manager")?
            .remove("manifestSha256");
        let manifest = object(&read_pin(
            &self.root,
            "manager/manifest.json",
            row["manifestSha256"].as_str().unwrap(),
        )?)?;
        ensure!(manifest == claim, "Manager receipt mismatch");
        let file = entry(
            &self.root,
            if cfg!(windows) {
                "manager/forma-manager.exe"
            } else {
                "manager/forma-manager"
            },
        )?;
        ensure!(
            hash_file(&file)? == row["sha256"],
            "Manager executable changed"
        );
        install::native(&file)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            ensure!(
                file.metadata()?.permissions().mode() & 0o100 != 0,
                "Manager is not executable"
            );
        }
        Ok(file)
    }
    pub fn catalog(&self) -> Result<Catalog> {
        Catalog::open(&entry(&self.root, "packs")?)
    }
    pub fn inspect(&self) -> Result<Value> {
        self.manager()?;
        self.server()?;
        let catalog = self.catalog()?;
        for r in catalog.recipes().as_array().unwrap() {
            catalog.prepare(r["id"].as_str().unwrap(), &json!({}))?;
        }
        self.components()
    }
}
impl Manager {
    pub fn bundle(&self) -> Result<Option<Bundle>> {
        let path = self.root.join("bundle.json");
        if !store::safe(&path)? {
            return Ok(None);
        }
        profile::protected(&path)?;
        Ok(Some(serde_json::from_value(object(&data(&path, 32768)?)?)?))
    }
    pub fn install_bundle(&self, bundle: &Bundle, check: bool) -> Result<Installation> {
        let _guard = guard(&self.root.join("bundle.guard"))?;
        bundle.inspect()?;
        let source = bundle.server()?;
        let old = self.active()?;
        let result = self.install(Some(&source), check)?;
        if !check
            && let Err(err) =
                store::atomic(&self.root.join("bundle.json"), &serde_json::to_vec(bundle)?)
        {
            self.rollback_activation(&result.digest, old.as_ref())?;
            return Err(err);
        }
        Ok(result)
    }
    fn rollback_activation(&self, failed: &str, old: Option<&Installation>) -> Result<()> {
        let _lock = guard(&self.root.join("install.guard"))?;
        let path = self.root.join("active");
        ensure!(
            data(&path, 64)? == failed.as_bytes(),
            "another activation superseded this transaction"
        );
        if let Some(old) = old {
            self.installed(&old.digest)?;
            store::atomic(&path, old.digest.as_bytes())?;
        } else {
            fs::remove_file(path)?;
        }
        Ok(())
    }
    /// Validate local inputs and return a review without activating a build.
    pub fn preview_creation(&self, request: &Create<'_>, prepare_only: bool) -> Result<Value> {
        schema::slug(request.name)?;
        let mut review = request.plan.preview().clone();
        let mut failures = Vec::new();
        let active = self.active()?;
        let bundle = self.bundle()?;
        if request.port == 0 {
            failures.push("invalid_port");
        }
        if self.index(request.name).try_exists()?
            || request.parent.join(request.name).try_exists()?
        {
            failures.push("profile_exists");
        }
        if storage(request.parent)? < review["freeBytes"].as_u64().unwrap() {
            failures.push("insufficient_space");
        }
        if !prepare_only {
            if let Some(b) = &bundle {
                b.inspect()?;
            }
            if let Some(source) = request.source {
                self.install(Some(source), true)?;
            } else if active.is_none() && bundle.is_none() {
                failures.push("missing_server");
            }
        }
        review["profile"] = json!(request.name);
        review["port"] = json!(request.port);
        review["serverInstalled"] = json!(active.is_some());
        review["managerRegistered"] = json!(bundle.is_some());
        review["compatibilityFailures"] = json!(failures);
        Ok(review)
    }
    /// Does not launch Manager. Embedded callers already own that process.
    pub fn provision_server(
        &self,
        request: Create<'_>,
        cancel: &dyn Fn() -> bool,
        progress: &mut dyn FnMut(Value),
    ) -> Result<Profile> {
        let _transaction = guard(&self.root.join("provision.guard"))?;
        ensure!(!cancel(), Failure::Cancelled);
        let old = self.active()?;
        let bundle = self.bundle()?;
        if let Some(b) = &bundle {
            b.manager()?;
        }
        let fallback = if request.source.is_none() && old.is_none() {
            bundle.as_ref().map(Bundle::server).transpose()?
        } else {
            None
        };
        let source = request.source.or(fallback.as_ref());
        progress(json!({"phase":"verify","component":"server"}));
        ensure!(!cancel(), Failure::Cancelled);
        let installed = match source {
            Some(src) => self.install(Some(src), false)?,
            None => self.install(None, false)?,
        };
        let result = self.create_prepared(
            request.parent,
            request.name,
            request.port,
            request.plan,
            cancel,
            progress,
        );
        if result.is_err()
            && source.is_some()
            && old.as_ref().is_none_or(|o| o.digest != installed.digest)
        {
            self.rollback_activation(&installed.digest, old.as_ref())?;
        }
        result
    }
    /// Only an explicit CLI invocation starts Manager. No browser or shell.
    pub fn manager_command(&self) -> Result<std::process::Command> {
        let bundle = self
            .bundle()?
            .context("No approved Manager installed. Register a matching engineering bundle")?;
        let mut cmd = std::process::Command::new(bundle.manager()?);
        let base = self
            .root
            .parent()
            .context("missing application directory")?;
        cmd.current_dir(base)
            .arg("--store")
            .arg(&self.root)
            .arg("--data")
            .arg(base.join("manager"))
            .arg("--worlds")
            .arg(base.join("worlds"));
        Ok(cmd)
    }
    pub fn installations(&self) -> Result<Vec<Installation>> {
        let mut result = vec![];
        for f in fs::read_dir(self.root.join("installs"))? {
            if let Some(id) = f?
                .file_name()
                .to_str()
                .and_then(|s| s.strip_prefix("1.0.0-"))
            {
                result.push(self.installed(id)?);
            }
        }
        result.sort_by(|a, b| a.digest.cmp(&b.digest));
        Ok(result)
    }
    pub fn activate_installed(&self, id: &str) -> Result<Installation> {
        let _lock = guard(&self.root.join("install.guard"))?;
        let i = self.installed(id)?;
        store::atomic(&self.root.join("active"), id.as_bytes())?;
        Ok(i)
    }
    // A launch can use an unregistered profile. Hold a shared store pin
    // across verification and use, including every supervised restart.
    pub(super) fn pin_runtime(&self) -> Result<File> {
        let path = self.root.join("in-use.guard");
        if store::safe(&path)? {
            regular(&path)?;
        }
        let f = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        f.try_lock_shared().context(Failure::Busy)?;
        Ok(f)
    }
    /// Conservative GC. A registered running profile vetoes deletion even
    /// if its build identity cannot currently be recovered.
    pub fn remove_unused(&self, id: &str) -> Result<()> {
        let _registry = guard(&self.root.join("profiles.guard"))?;
        let _install = guard(&self.root.join("install.guard"))?;
        let _unused = guard(&self.root.join("in-use.guard"))?;
        self.installed(id)?;
        ensure!(
            !self.active()?.is_some_and(|i| i.digest == id),
            "active installation"
        );
        if let Some(bundle) = self.bundle()? {
            ensure!(bundle.server()?.digest != id, "retained by approved bundle");
        }
        let mut locks = Vec::new();
        for name in self.list()? {
            let p = self.profile(Some(&name))?;
            let owner = offline(&p)?;
            ensure!(
                !store::safe(&p.root.join("runtime/.supervisor.json"))?,
                "reconcile supervisor before removal"
            );
            locks.push(owner);
        }
        let root = self.location(id)?;
        let mut names = fs::read_dir(&root)?
            .map(|e| e.map(|f| f.file_name()))
            .collect::<std::io::Result<Vec<_>>>()?;
        names.sort();
        ensure!(
            names == ["artifact.json", "artifact.sig", "installer.pub", "payload"],
            "unrecognized files in installation"
        );
        let gc = tempfile::tempdir_in(self.root.join("installs"))?;
        fs::rename(&root, gc.path().join("removed"))?;
        gc.close()?;
        Ok(())
    }
}
pub struct Create<'a> {
    pub parent: &'a Path,
    pub name: &'a str,
    pub port: u16,
    pub plan: &'a Prepared,
    pub source: Option<&'a Source>,
}

/// A trusted adapter supplies an authenticated stream from its own allowlist.
/// Unverified bytes are private and unreachable until exact length and hash
/// match. Component-specific signature checks are still mandatory.
pub trait ApprovedSource {
    fn open(&self, sha256: &str) -> Result<Box<dyn std::io::Read + '_>>;
}
impl Manager {
    pub fn acquire(
        &self,
        source: &dyn ApprovedSource,
        sha: &str,
        bytes: u64,
        cancel: &dyn Fn() -> bool,
        progress: &mut dyn FnMut(u64),
    ) -> Result<PathBuf> {
        use std::io::Write;
        schema::check(
            &schema::ARTIFACT["properties"]["sha256"],
            &json!(sha),
            "artifact digest",
        )?;
        let base = self.root.join("objects");
        dir(&base)?;
        let dest = base.join(sha);
        let _lock = guard(&base.join(format!("{sha}.guard")))?;
        ensure!(!cancel(), Failure::Cancelled);
        if store::safe(&dest)? {
            ensure!(
                dest.metadata()?.len() == bytes && hash_file(&dest)? == sha,
                "damaged cached object"
            );
            return Ok(dest);
        }
        ensure!(
            bytes > 0 && storage(&base)? >= bytes,
            "insufficient storage"
        );
        let mut reader = source.open(sha)?;
        let mut file = tempfile::NamedTempFile::new_in(&base)?;
        let mut buf = [0; 65536];
        let mut total = 0;
        loop {
            ensure!(!cancel(), Failure::Cancelled);
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            ensure!(total <= bytes, "oversize artifact");
            file.write_all(&buf[..n])?;
            progress(total);
        }
        file.as_file().sync_all()?;
        ensure!(
            total == bytes && hash_file(file.path())? == sha,
            "truncated or invalid artifact"
        );
        ensure!(!cancel(), Failure::Cancelled);
        file.persist_noclobber(&dest).map_err(|e| e.error)?;
        Ok(dest)
    }
}

impl Manager {
    /// Supervise the launch only. Manager owns its own persistent database
    /// and may serve other profiles. Never kill it on one server's shutdown.
    pub fn ensure_manager(&self) -> Result<()> {
        if let Some(mut child) = self.launch_manager(false)? {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        Ok(())
    }
    pub fn run_manager(&self) -> Result<()> {
        let mut child = self
            .launch_manager(true)?
            .context("Manager already running")?;
        ensure!(child.wait()?.success(), "Manager exited with an error");
        Ok(())
    }
    fn launch_manager(&self, foreground: bool) -> Result<Option<std::process::Child>> {
        use std::io::IsTerminal;
        let _gate = guard(&self.root.join("manager-start.guard"))?;
        let mut command = self.manager_command()?;
        let data = self
            .root
            .parent()
            .context("missing data root")?
            .join("manager");
        dir(&data)?;
        let lock = data.join("manager.lock");
        let running = || -> Result<bool> {
            if !store::safe(&lock)? {
                return Ok(false);
            }
            regular(&lock)?;
            match File::open(&lock)?.try_lock_shared() {
                Ok(()) => Ok(false),
                Err(fs::TryLockError::WouldBlock) => Ok(true),
                Err(e) => Err(e.into()),
            }
        };
        let owner = data.join("manager-owner.json");
        let program = PathBuf::from(command.get_program());
        let image = hash_file(&program)?;
        if running()? {
            let record = object(&super::data(&owner, 4096)?)
                .context("unrecognized Manager owner. Stop it or use provider supervision")?;
            let pid = u32::try_from(record["pid"].as_u64().context("missing Manager PID")?)?;
            let birth = platform::birth(pid, &program)?.context("stale Manager PID")?;
            ensure!(
                record["birth"] == birth && record["image"] == image && running()?,
                "Manager changed. Restart Manager with the approved bundle"
            );
            return Ok(None);
        }
        // Manager prints the initial pairing code on stderr. Never send it to
        // a redirected server log or retain the supervisor's output pipes.
        if !foreground {
            command.stdout(std::process::Stdio::null());
            if !std::io::stderr().is_terminal() {
                command.stderr(std::process::Stdio::null());
            }
        }
        let mut child = command
            .stdin(std::process::Stdio::null())
            .spawn()
            .context("cannot start verified Manager")?;
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = child.try_wait()? {
                bail!("Manager exited during startup ({status})")
            }
            if running()? {
                let pid = child.id();
                let birth = platform::birth(pid, &program)?
                    .context("Manager exited before registration")?;
                ensure!(
                    hash_file(&program)? == image && running()? && child.try_wait()?.is_none(),
                    "Manager changed during startup"
                );
                store::atomic(
                    &owner,
                    &encoded(&json!({"pid":pid,"birth":birth,"image":image}))?,
                )?;
                return Ok(Some(child));
            }
            ensure!(
                Instant::now() < deadline,
                "Manager ownership was not established. Inspect Manager before retry"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
