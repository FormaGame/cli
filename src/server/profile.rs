use super::*;
#[path = "settings.rs"]
pub(super) mod settings;
use crate::{
    archive::Project,
    cache::digest,
    resolver::{Lock, Requirements},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
};

#[derive(Clone)]
pub struct Profile {
    pub(crate) root: PathBuf,
    pub(crate) name: String,
}
pub struct Validated {
    pub config: Value,
    pub address: SocketAddr,
    pub order: Vec<String>,
    pub digest: String,
}
pub(super) const DIRS: [&str; 7] = [
    "operator",
    "experience",
    "data",
    "logs",
    "backups",
    "cache",
    "runtime",
];
impl Manager {
    pub(super) fn index(&self, name: &str) -> PathBuf {
        self.root.join("profiles").join(format!("{name}.json"))
    }
    pub fn list(&self) -> Result<Vec<String>> {
        let mut names = vec![];
        for item in fs::read_dir(self.root.join("profiles"))? {
            let path = item?.path();
            if path.extension().is_some_and(|v| v == "json") {
                let name = path
                    .file_stem()
                    .unwrap()
                    .to_str()
                    .context("non-UTF8 profile name")?;
                schema::slug(name)?;
                names.push(name.to_owned());
            }
        }
        names.sort();
        Ok(names)
    }
    pub fn profile(&self, selection: Option<&str>) -> Result<Profile> {
        self.resolve_profile(selection)
            .context(Failure::InvalidProfile)
    }
    fn resolve_profile(&self, selection: Option<&str>) -> Result<Profile> {
        if let Some(name) = selection {
            schema::slug(name)?;
            let path: PathBuf = serde_json::from_slice(
                &data(&self.index(name), 32768)
                    .context("unknown profile. Run forma server list")?,
            )?;
            let profile = Profile::open(&path)?;
            ensure!(
                profile.name == name,
                "registered profile identity changed. Restore server.toml"
            );
            Ok(profile)
        } else {
            let cwd = std::env::current_dir()?;
            let root = cwd
                .ancestors()
                .find(|p| p.join("server.toml").exists() || p.join(".deployment.json").exists())
                .context("enter a profile folder or use --profile NAME")?;
            Profile::open(root)
        }
    }
    pub fn create(&self, parent: &Path, name: &str, port: u16) -> Result<Profile> {
        self.create_with(parent, name, port, |_| Ok(()))
    }
    pub(super) fn create_with(
        &self,
        parent: &Path,
        name: &str,
        port: u16,
        prepare: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<Profile> {
        schema::slug(name)?;
        ensure!(port > 0, "port must be 1–65535");
        let _lock = guard(&self.root.join("profiles.guard"))?;
        let parent = parent.canonicalize()?;
        ensure!(
            !parent.starts_with(&self.root)
                && !parent.ancestors().any(|p| [
                    "server.toml",
                    "experience.toml",
                    "package.toml",
                    "forma.toml"
                ]
                .iter()
                .any(|n| p.join(n).exists())),
            "create profiles outside installations and projects"
        );
        let target = parent.join(name);
        let index = self.index(name);
        ensure!(
            !store::safe(&target)? && !store::safe(&index)?,
            "profile already exists. Choose a unique name"
        );
        let tmp = tempfile::Builder::new()
            .prefix(".forma-new-")
            .tempdir_in(&parent)?;
        let stage = tmp.path().join(name);
        dir(&stage)?;
        for n in DIRS {
            dir(&stage.join(n))?;
        }
        let text = include_str!("contract/server.toml")
            .replace("profile = \"greybox\"", &format!("profile = \"{name}\""))
            .replace("port = 7777", &format!("port = {port}"));
        store::atomic(&stage.join("server.toml"), text.as_bytes())?;
        prepare(&stage)?;
        Profile::open(&stage)?.validate()?;
        ensure!(!store::safe(&target)?, "profile destination appeared");
        fs::rename(&stage, &target)?;
        if let Err(err) = store::atomic(&index, &serde_json::to_vec(&target)?) {
            fs::rename(&target, &stage)
                .context("registration failed. Recover the prepared folder with server import")?;
            return Err(err);
        }
        Profile::open(&target)
    }
}
fn parse<T: serde::de::DeserializeOwned>(file: &Path) -> Result<T> {
    let raw = data(file, 1 << 20)?;
    toml::from_str(std::str::from_utf8(&raw)?).map_err(|e| {
        anyhow::anyhow!(
            "invalid TOML near byte {}. Check syntax and field types",
            e.span().map_or(0, |s| s.start)
        )
    })
}
impl Profile {
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn path(&self) -> &Path {
        &self.root
    }
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_private(path).context(Failure::InvalidProfile)
    }
    fn open_private(path: &Path) -> Result<Self> {
        ensure!(
            store::safe(path)? && path.is_dir(),
            "missing profile directory"
        );
        let root = path.canonicalize()?;
        ensure!(
            !root
                .ancestors()
                .any(|p| ["package.toml", "experience.toml", "forma.toml"]
                    .iter()
                    .any(|n| p.join(n).exists())),
            "use a private profile outside any experience or package"
        );
        ensure!(
            !root
                .ancestors()
                .skip(1)
                .any(|p| p.join("server.toml").exists()),
            "nested profiles are ambiguous. Move the profile outside its parent"
        );
        platform::private(&root).context("restrict profile folder to its operator")?;
        let name = root
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid profile path")?
            .to_owned();
        schema::slug(&name)?;
        Ok(Self { root, name })
    }
    pub fn validate(&self) -> Result<Validated> {
        self.validate_inner(true, None)
            .context(Failure::InvalidProfile)
    }
    pub(super) fn read_only(&self) -> Result<Validated> {
        self.validate_inner(false, None)
            .context(Failure::InvalidProfile)
    }
    pub(super) fn validate_inner(
        &self,
        probe: bool,
        candidate: Option<&[u8]>,
    ) -> Result<Validated> {
        ensure!(
            !store::safe(&self.root.join("server.json"))?,
            "legacy server.json conflicts with server.toml. Move it aside after manual migration"
        );
        for n in [
            "selection.json",
            "permissions.json",
            "config",
            "access.json",
            "network.json",
            "security.json",
        ] {
            ensure!(
                !store::safe(&self.root.join(n))?,
                "misplaced {n}. Use reviewed operator pins"
            );
        }
        for n in DIRS.into_iter().chain(["staged"]) {
            let path = self.root.join(n);
            if store::safe(&path)? {
                ensure!(path.is_dir(), "{n}: expected directory");
                platform::private(&path).with_context(|| format!("protect {n} directory"))?;
            }
        }
        if probe {
            for n in ["data", "runtime", "logs", "cache", "backups"] {
                let path = self.root.join(n);
                tempfile::NamedTempFile::new_in(if path.exists() { &path } else { &self.root })
                    .with_context(|| format!("grant the operator write access to {n}"))?;
            }
        }
        let config = self.root.join("server.toml");
        protected(&config).context("protect server.toml")?;
        let raw = match candidate {
            Some(bytes) => {
                ensure!(bytes.len() <= 1 << 20, "profile too large");
                bytes.to_vec()
            }
            None => data(&config, 1 << 20).context("restore server.toml")?,
        };
        let t: toml::Value = toml::from_str(std::str::from_utf8(&raw)?).map_err(|e| {
            anyhow::anyhow!(
                "server.toml: invalid syntax near byte {}",
                e.span().map_or(0, |s| s.start)
            )
        })?;
        let doc = serde_json::to_value(t)?;
        schema::check(&schema::SERVER, &doc, "server.toml")?;
        ensure!(
            doc["profile"] == self.name,
            "server.toml.profile must match the folder name"
        );
        ensure!(
            !doc["name"].as_str().unwrap().trim().is_empty(),
            "server.toml.name cannot be blank"
        );
        let ip = doc["bind"]
            .as_str()
            .unwrap()
            .parse::<std::net::IpAddr>()
            .context("server.toml.bind needs a literal IP address")?;
        ensure!(
            ip.is_loopback() && doc["visibility"] == "private",
            "server.toml.bind and visibility require private loopback until authenticated networking is available"
        );
        ensure!(
            doc["map"] == "/Game/Maps/Greybox",
            "server.toml.map needs an approved cooked digest. Use /Game/Maps/Greybox"
        );
        let a = &doc["admission"];
        ensure!(
            doc["identity"]["mode"] == "verified" || a["graceSeconds"].as_u64().unwrap_or(0) == 0,
            "reconnect grace requires verified identity"
        );
        let priority = a["priority"].as_array().unwrap();
        let whitelist = a["whitelist"].as_array().unwrap();
        ensure!(
            a["reserved"].as_u64() <= doc["maxPlayers"].as_u64()
                && (a["reserved"] == 0 || !priority.is_empty()),
            "server.toml.admission.reserved requires priority IDs and cannot exceed maxPlayers"
        );
        ensure!(
            whitelist.is_empty() != (a["mode"] == "whitelist")
                && (whitelist.is_empty() || priority.iter().all(|v| whitelist.contains(v))),
            "server.toml.admission.whitelist must match mode and include priority IDs"
        );
        let mut order = vec![];
        let mut graph_info = Graph::default();
        let roots = doc["resources"]["start"].as_array().unwrap();
        let empty = doc["experience"] == "none";
        ensure!(
            empty == roots.is_empty() && empty == (doc["resources"]["lockSha256"] == "none"),
            "server.toml.resources: set start and lockSha256 together with experience"
        );
        if empty && self.root.join("experience").exists() {
            exact(&self.root.join("experience"), std::iter::empty())?;
        }
        if !empty {
            let base = self.root.join("experience");
            let bytes = data(&base.join("forma.lock"), 1 << 20)
                .context("missing experience/forma.lock. Install and freeze dependencies")?;
            ensure!(
                doc["resources"]["lockSha256"] == digest(&bytes),
                "server.toml.resources.lockSha256: review and pin exact experience/forma.lock bytes"
            );
            graph_info = graph(&base, &bytes, roots)?;
            order = graph_info.order.clone();
        }
        settings::validate(
            &self.root.join("operator"),
            &doc["operator"],
            &graph_info,
            a["priorityResource"].as_str(),
        )?;
        let data_dir = self.root.join("data");
        let need = if doc["storage"]["mode"] == "persistent" {
            doc["storage"]["quotaMiB"].as_u64().unwrap() << 20
        } else {
            1
        };
        ensure!(
            storage(if data_dir.exists() {
                &data_dir
            } else {
                &self.root
            })? >= need,
            "server.toml.storage: insufficient writable space"
        );
        Ok(Validated {
            address: SocketAddr::new(ip, doc["port"].as_u64().unwrap() as u16),
            config: doc,
            order,
            digest: digest(&raw),
        })
    }
}
pub(super) fn protected(path: &Path) -> Result<()> {
    regular(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = path.symlink_metadata()?;
        ensure!(
            m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0,
            "use an operator-owned file without shared write permissions"
        );
    }
    #[cfg(windows)]
    platform::private(path)?;
    Ok(())
}
type Caps = BTreeMap<String, Vec<String>>;
#[derive(Default)]
struct Graph {
    order: Vec<String>,
    caps: Caps,
    providers: BTreeMap<String, String>,
}

fn exact<'a>(root: &Path, names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut expected = BTreeSet::new();
    for name in names {
        let path = Path::new(name);
        for parent in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
            expected.insert(parent.to_owned());
        }
        regular(&root.join(path)).with_context(|| format!("missing or unsafe {name}"))?;
    }
    for entry in walkdir::WalkDir::new(root)
        .min_depth(1)
        .follow_root_links(false)
    {
        let item = entry?;
        ensure!(
            store::safe(item.path())? && expected.remove(item.path().strip_prefix(root)?),
            "unexpected entry in {}. Restore the exact approved inventory",
            root.display()
        );
    }
    ensure!(expected.is_empty(), "missing approved files");
    Ok(())
}
fn graph(base: &Path, bytes: &[u8], roots: &[Value]) -> Result<Graph> {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Experience {
        schema: u32,
        dependencies: Requirements,
        sources: Requirements,
    }
    let exp: Experience = parse(&base.join("experience.toml")).context(
        "experience/experience.toml: use explicit packages/ sources for offline verification",
    )?;
    let lock: Lock = toml::from_str(std::str::from_utf8(bytes)?)
        .map_err(|_| anyhow::anyhow!("invalid experience/forma.lock"))?;
    lock.validate()?;
    ensure!(
        exp.schema == 1
            && exp.dependencies == lock.roots
            && exp.sources.len() == lock.package.len(),
        "experience.toml does not match lock. Run forma install --frozen"
    );
    let installed = base.join("resources");
    let live = store::safe(&installed)?;
    let retained = store::safe(&base.join("packages"))?;
    if live {
        ensure!(installed.is_dir(), "expected installed directory");
        let entries = fs::read_dir(&installed)?
            .map(|e| e.map(|f| f.file_name()))
            .collect::<std::io::Result<BTreeSet<_>>>()?;
        ensure!(
            entries
                == lock
                    .package
                    .iter()
                    .map(|r| std::ffi::OsString::from(&r.id))
                    .collect(),
            "installed graph differs from forma.lock. Restore with forma install --frozen"
        );
    }
    let mut graph = BTreeMap::new();
    let mut caps = Caps::new();
    for p in &lock.package {
        // Validate the exact signed/pinned bytes first. Legacy ./ spellings
        // are resolved in memory only, with the same component checks.
        let origin = crate::local::package_origin(&p.origin)?;
        ensure!(
            p.source == "path"
                && exp.sources.get(&p.id) == Some(&p.origin)
                && origin.starts_with("packages/"),
            "{} requires an explicit locked packages/ source",
            p.id
        );
        crate::manifest::safe_path(&origin)?;
        let load = |rel: &str, installed: bool| -> Result<Project> {
            let mut path = base.to_owned();
            for part in rel.split('/') {
                path.push(part);
                ensure!(
                    store::safe(&path)? && path.is_dir(),
                    "missing or linked package {}",
                    p.id
                );
            }
            let project = Project::load(&path)?;
            if installed {
                exact(&path, project.names().map(String::as_str))?;
            } else {
                for file in project.names() {
                    regular(&path.join(file))?;
                }
            }
            ensure!(
                project.checksum()? == p.checksum,
                "{} checksum differs from forma.lock ({rel})",
                p.id
            );
            Ok(project)
        };
        let project = if live {
            if retained {
                load(&origin, false)?;
            }
            load(&format!("resources/{}", p.id), true)?
        } else {
            load(&origin, false)?
        };
        let m = project.manifest();
        ensure!(
            m.package.id == p.id
                && m.package.version == p.version
                && m.package.kind == p.kind
                && m.artifact_role.is_none()
                && m.dependencies.keys().eq(p.dependencies.iter()),
            "{}: package metadata, dependencies or checksum differ from forma.lock",
            p.id
        );
        for (id, range) in &m.dependencies {
            ensure!(
                crate::resolver::satisfies(
                    range,
                    &lock
                        .package
                        .iter()
                        .find(|d| &d.id == id)
                        .context("missing dependency")?
                        .version
                )?,
                "{}: incompatible dependency {id}",
                p.id
            );
        }
        if let Some(r) = &m.package.runtime {
            ensure!(
                semver::VersionReq::parse(r)?.matches(&semver::Version::parse(VERSION)?),
                "{}: incompatible runtime",
                p.id
            );
        }
        ensure!(
            m.package.capabilities.iter().all(|c| KNOWN.contains(c)),
            "{}: unknown capability",
            p.id
        );
        graph.insert(p.id.clone(), p.dependencies.clone());
        if p.kind == "resource" {
            caps.insert(p.id.clone(), m.package.capabilities.clone());
        }
    }
    let mut needed = BTreeSet::new();
    let mut todo = vec![];
    for root in roots {
        let name = root.as_str().unwrap();
        ensure!(
            lock.roots.contains_key(name),
            "server.toml.resources.start: unknown root {name}"
        );
        todo.push(name.to_owned());
    }
    while let Some(name) = todo.pop() {
        if needed.insert(name.clone()) {
            todo.extend(graph[&name].iter().cloned());
        }
    }
    let mut order = vec![];
    while !needed.is_empty() {
        let wave: Vec<_> = needed
            .iter()
            .filter(|id| graph[*id].iter().all(|d| !needed.contains(d)))
            .cloned()
            .collect();
        ensure!(!wave.is_empty(), "cyclic dependencies");
        for id in wave {
            needed.remove(&id);
            if caps.contains_key(&id) {
                order.push(id);
            }
        }
    }
    caps.retain(|k, _| order.contains(k));
    let providers = lock
        .package
        .iter()
        .filter(|p| {
            caps.contains_key(&p.id)
                && roots
                    .iter()
                    .any(|r| *r == p.id || graph[r.as_str().unwrap()].contains(&p.id))
        })
        .map(|p| (p.id.clone(), p.version.clone()))
        .collect();
    Ok(Graph {
        order,
        caps,
        providers,
    })
}
pub(super) static KNOWN: std::sync::LazyLock<BTreeSet<String>> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("contract/capabilities.json")).unwrap()
});
fn policy(key: &str, v: &Value, caps: &Caps) -> Result<()> {
    let rule = match key {
        "security" => &schema::SECURITY,
        "network" => &schema::NETWORK,
        _ => &schema::ACCESS,
    };
    schema::check(rule, v, &format!("operator/{key}.json"))?;
    if key == "network" {
        for (owner, ways) in v["routes"].as_object().unwrap() {
            let grants = caps
                .get(owner)
                .context("operator/network.json: route owner is not a started resource")?;
            for direction in ways.as_object().unwrap().keys() {
                let send = if direction == "toClient" {
                    "network.server"
                } else {
                    "network.client"
                };
                ensure!(
                    [send, "network.receive"]
                        .iter()
                        .all(|c| grants.iter().any(|g| g == c)),
                    "operator/network.json: {owner} lacks requested network capabilities"
                );
            }
        }
    }
    if key == "security" {
        let check = |scope: &Value| -> Result<()> {
            for field in ["allow", "deny"] {
                if let Some(list) = scope[field].as_array() {
                    ensure!(
                        list.iter().all(|v| KNOWN.contains(v.as_str().unwrap())),
                        "operator/security.json: unknown capability"
                    );
                }
            }
            Ok(())
        };
        check(v)?;
        for entry in v["resources"].as_object().unwrap().values() {
            check(entry)?;
            for role in ["client", "server", "standalone"] {
                check(&entry[role])?;
            }
        }
    }
    Ok(())
}
