use super::{Change, Id, Patch, Role, State, snapshot};
use crate::{
    archive::Project,
    cache,
    identity::{Account, namespace::Record, publish::plan::Plan},
    namespace, package_id, registry, resolver, transport,
};
use anyhow::{Context, Result, bail, ensure};
use std::{fs, io::Read, path::Path};
use toml_edit::{DocumentMut, value};

pub fn fixture_root(raw: String) -> Result<String> {
    if raw.contains("://") {
        let url = registry::base(&raw)?;
        // The HTTP client also restricts DNS results and redirects to this loopback origin.
        ensure!(
            url.scheme() == "http",
            "artifact mock must use loopback HTTP"
        );
        return Ok(url.to_string());
    }
    ensure!(
        !raw.starts_with("//")
            && !raw.starts_with("\\\\")
            && Path::new(&raw).symlink_metadata()?.is_dir(),
        "expected a local artifact directory"
    );
    Ok(fs::canonicalize(raw)?
        .to_str()
        .context("invalid fixture path")?
        .to_string())
}

fn artifact(source: &str, name: &str, r: &registry::Release, offline: bool) -> Result<Project> {
    let bytes = if source.starts_with("http://") {
        ensure!(
            !offline,
            "offline validation requires local artifact fixtures"
        );
        let root = registry::base(&fixture_root(source.into())?)?;
        transport::Http::new(root.clone()).get(root.join(name)?, r.size, true)?
    } else {
        let path = Path::new(source).join(name);
        ensure!(
            path.symlink_metadata()?.is_file(),
            "unsafe fixture artifact"
        );
        let mut data = vec![];
        fs::File::open(path)?
            .take(r.size + 1)
            .read_to_end(&mut data)?;
        data
    };
    ensure!(
        bytes.len() as u64 == r.size && cache::digest(&bytes) == r.sha256,
        "artifact size or checksum mismatch"
    );
    let project = Project::inspect_bytes(&bytes)?;
    for (file, data) in project.entries() {
        let ext = file.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        ensure!(
            !matches!(
                ext.as_str(),
                "com" | "msi" | "scr" | "ps1" | "vbs" | "jar" | "app" | "bin" | "py"
            ) && ![
                b"MZ".as_slice(),
                b"\x7fELF",
                b"#!",
                b"\xcf\xfa\xed\xfe",
                b"\xfe\xed\xfa\xcf"
            ]
            .iter()
            .any(|magic| data.starts_with(magic)),
            "unexpected executable content in {file}"
        );
    }
    Ok(project)
}

impl State {
    fn owner_record(&self, id: &str) -> Result<Record> {
        namespace(id)?;
        let path = format!("namespaces/{id}.toml");
        snapshot::ownership(
            &path,
            self.files
                .get(&path)
                .context("namespace has no trusted owner")?,
        )
    }
    fn package_record(&self, id: &str) -> Result<registry::Record> {
        let path = snapshot::package_path(id)?;
        snapshot::package(
            &path,
            self.files
                .get(&path)
                .with_context(|| format!("unknown package {id}"))?,
        )
    }
    fn patch(&self, path: String, after: String, description: String) -> Patch {
        Patch {
            before: self.files.get(&path).cloned(),
            path,
            after,
            description,
        }
    }
    fn publication(&self, path: &str, text: &str, actor: &Account, offline: bool) -> Result<Patch> {
        let next = snapshot::package(path, text)?;
        let p = &next.package;
        self.owner_record(&p.namespace)?.permission(actor)?;
        let prior = self.files.get(path);
        let old = prior.map(|s| snapshot::package(path, s)).transpose()?;
        let mut added = next.versions.iter().filter(|(version, _)| {
            !old.as_ref()
                .is_some_and(|o| o.versions.contains_key(*version))
        });
        let (version, r) = added
            .next()
            .context("publication must add a new immutable version")?;
        ensure!(
            added.next().is_none()
                && next.versions.len() == old.as_ref().map_or(1, |o| o.versions.len() + 1),
            "expected one new version and no deletions"
        );
        ensure!(
            !r.yanked && r.publisher == format!("github:{}", actor.id()),
            "unexpected publisher or withdrawn release"
        );
        let name = format!("{}-{version}.forma", p.id);
        ensure!(
            r.url.ends_with(&format!("/{name}")),
            "incorrect artifact name"
        );
        let project = artifact(
            self.artifacts
                .as_deref()
                .context("configure --artifacts at sandbox initialization")?,
            &name,
            r,
            offline,
        )?;
        let manifest = project.manifest();
        ensure!(
            manifest.package.id == p.id
                && manifest.package.version == *version
                && manifest.dependencies == r.dependencies,
            "artifact identity, version or dependencies differ"
        );
        let mono = r.url.ends_with(&format!("/{}-v{version}/{name}", p.id));
        let plan = Plan::from_project(project, mono)?;
        ensure!(
            r.url == plan.url(&plan.assets[0]),
            "unapproved artifact location"
        );
        // Reconstruct from trusted history and inspected bytes. Compare all fields
        // including extensions, without trusting submitter-provided change flags.
        let expected = plan.metadata(
            prior.map(String::as_str),
            actor.id(),
            &r.published_at.to_string(),
        )?;
        ensure!(
            toml::from_str::<toml::Value>(&expected)? == toml::from_str::<toml::Value>(text)?,
            "metadata disagrees with artifact or alters history"
        );
        resolver::resolve(
            r.dependencies.clone(),
            &mut Default::default(),
            &[],
            |dep| {
                if dep == p.id {
                    return Ok(vec![]);
                }
                let dep_path = snapshot::package_path(dep)?;
                let Some(entry) = self.files.get(&dep_path) else {
                    return Ok(vec![]);
                };
                snapshot::package(&dep_path, entry)?.candidates("sandbox".into(), None)
            },
        )
        .context("unresolvable registry dependencies")?;
        Ok(self.patch(
            path.into(),
            text.into(),
            format!("Publish {}@{version}", p.id),
        ))
    }

    fn membership(&self, id: &str, target: Id, actor: &Account, change: &Change) -> Result<Patch> {
        let mut record = self.owner_record(id)?;
        ensure!(
            record.permission(actor)? == "Owner",
            "only the current owner can manage membership"
        );
        let member = Account::github(target);
        ensure!(
            !record.owner.same(&member),
            "owner changes require a distinct transfer recipient"
        );
        let remove = |record: &mut Record| {
            record.maintainers.retain(|a| !a.same(&member));
            record.contributors.retain(|a| !a.same(&member));
        };
        let action = match change {
            Change::Invite { role, .. } => {
                ensure!(record.role(&member).is_none(), "account already a member");
                match role {
                    Role::Maintainer => {
                        record.maintainers.push(member.clone());
                        "Invite maintainer"
                    }
                    Role::Contributor => {
                        record.contributors.push(member.clone());
                        "Invite contributor"
                    }
                }
            }
            Change::Remove { .. } => {
                ensure!(record.role(&member).is_some(), "account is not a member");
                remove(&mut record);
                "Remove member"
            }
            Change::Transfer { .. } => {
                remove(&mut record);
                record.owner = member.clone();
                "Transfer ownership"
            }
            _ => unreachable!(),
        };
        record.validate(id)?;
        Ok(self.patch(
            format!("namespaces/{id}.toml"),
            toml::to_string_pretty(&record)?,
            format!("{action} {id} github:{target}"),
        ))
    }

    pub(super) fn check(&self, change: &Change, author: Id, offline: bool) -> Result<Patch> {
        let actor = Account::github(author);
        let reserved = snapshot::config(&self.files)?;
        let patch = match change {
            Change::Submission { path, text } if path.starts_with("namespaces/") => {
                let record = snapshot::ownership(path, text)?;
                let id = record.namespace.id.as_str();
                ensure!(
                    !self.files.contains_key(path),
                    "ownership updates require a separate governance request"
                );
                ensure!(
                    !matches!(id, "forma" | "formagame") && !reserved.iter().any(|s| s == id),
                    "reserved namespace"
                );
                ensure!(
                    record.namespace.status == "active"
                        && record.owner.same(&actor)
                        && record.maintainers.is_empty()
                        && record.contributors.is_empty(),
                    "claim must assign only the requesting account"
                );
                self.patch(path.clone(), text.clone(), format!("Claim {id}"))
            }
            Change::Submission { path, text } if path.starts_with("packages/") => {
                self.publication(path, text, &actor, offline)?
            }
            Change::Submission { .. } => bail!("unrelated registry file change"),
            Change::Invite {
                namespace, account, ..
            }
            | Change::Remove { namespace, account }
            | Change::Transfer { namespace, account } => {
                self.membership(namespace, *account, &actor, change)?
            }
            Change::Withdrawal { package, yank } => {
                let (id, v) = package
                    .split_once('@')
                    .context("expected package.id@version")?;
                let role = self.owner_record(package_id(id)?)?.permission(&actor)?;
                ensure!(
                    role == "Owner" || self.maintainer_yanks,
                    "maintainer withdrawals disabled by policy"
                );
                let record = self.package_record(id)?;
                ensure!(record.package.status != "suspended", "package suspended");
                ensure!(
                    record.versions.get(v).context("unknown version")?.yanked != *yank,
                    "withdrawal state already set"
                );
                let path = snapshot::package_path(id)?;
                let mut doc = self.files[&path].parse::<DocumentMut>()?;
                doc["versions"][v]["yanked"] = value(*yank);
                let action = if *yank { "Yank" } else { "Unyank" };
                self.patch(path, doc.to_string(), format!("{action} {package}"))
            }
            Change::Deprecate { id, replacement } => {
                ensure!(
                    self.owner_record(package_id(id)?)?.permission(&actor)? == "Owner",
                    "deprecation requires owner"
                );
                ensure!(
                    self.package_record(id)?.package.status == "active",
                    "package is not active"
                );
                let path = snapshot::package_path(id)?;
                let mut doc = self.files[&path].parse::<DocumentMut>()?;
                doc["package"]["status"] = value("deprecated");
                if let Some(other) = replacement {
                    ensure!(
                        other != id && self.package_record(other)?.package.status == "active",
                        "expected a distinct active replacement"
                    );
                    doc["package"]["replacement"] = value(other);
                }
                self.patch(path, doc.to_string(), format!("Deprecate {id}"))
            }
        };
        if patch.path.starts_with("packages/") {
            snapshot::package(&patch.path, &patch.after)?;
        }
        Ok(patch)
    }
}
