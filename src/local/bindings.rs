//! Experience-local static registry aliases. Matching is exact, then namespace,
//! then the default. A failed request never selects another provider.
use super::{Experience, experience_file, transaction};
use crate::{namespace, package_id, registry};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use toml_edit::{DocumentMut, Item, Table, value};

#[derive(clap::Subcommand)]
pub enum RegistryCommand {
    List,
    Info { name: String },
    Add { name: String, url: String },
    Bind { target: String, name: String },
    Unbind { target: String },
    Remove { name: String },
}

impl Experience {
    pub(super) fn parse(text: &str) -> Result<Self> {
        ensure!(
            text.len() as u64 <= super::EXP_LIMIT,
            "experience exceeds 2 MiB"
        );
        let mut exp: Self =
            toml::from_str(text).map_err(|_| anyhow::anyhow!("invalid experience manifest"))?;
        ensure!(exp.schema == 1, "unsupported experience schema");
        let mut urls = BTreeSet::new();
        for (name, url) in &exp.registries {
            namespace(name)?;
            let base = registry::base(url)?;
            ensure!(
                name != "official"
                    && base.as_str() != registry::OFFICIAL
                    && urls.insert(base.to_string()),
                "reserved or duplicate registry"
            );
        }
        for id in exp.dependencies.keys().chain(exp.sources.keys()) {
            package_id(id)?;
        }
        for (id, archive) in &exp.unlisted {
            package_id(id)?;
            ensure!(
                !exp.sources.contains_key(id) && exp.binding(id).is_none(),
                "source changed for {id}: conflicting unlisted binding"
            );
            archive.validate()?;
        }
        for archive in exp.unlisted.values_mut() {
            archive.url = crate::transport::url(&archive.url)?.to_string();
        }
        ensure!(
            exp.dependencies.len() <= 256,
            "too many direct dependencies"
        );
        for req in exp.dependencies.values() {
            semver::VersionReq::parse(req).context("invalid dependency requirement")?;
        }
        for (id, path) in &exp.sources {
            super::local_path(path)?;
            ensure!(
                exp.binding(id).is_none(),
                "source changed for {id}: conflicting path and registry bindings"
            );
        }
        for (target, name) in &exp.bindings {
            if target.contains('.') {
                package_id(target)?;
            } else {
                namespace(target)?;
            }
            exp.alias(name)?;
        }
        if let Some(root) = &exp.registry {
            registry::base(root)?;
        }
        Ok(exp)
    }
    pub(super) fn alias<'a>(&'a self, name: &str) -> Result<&'a str> {
        if name == "official" {
            return Ok(registry::OFFICIAL);
        }
        self.registries
            .get(name)
            .map(String::as_str)
            .context("unknown registry alias")
    }
    pub(super) fn binding(&self, id: &str) -> Option<&String> {
        self.bindings
            .get(id)
            .or_else(|| self.bindings.get(id.split('.').next()?))
    }
    pub(super) fn root(&self, id: &str) -> Result<Option<&str>> {
        match self.binding(id) {
            Some(name) => Ok(Some(self.alias(name)?)),
            None => Ok(self.registry.as_deref()),
        }
    }
}

pub(crate) fn select(raw: Option<String>, id: Option<&str>) -> Result<String> {
    if let Some(s) = &raw
        && (s == "official" || s.contains("://"))
    {
        return Ok(registry::base(s)?.to_string());
    }
    let Some(file) = experience_file()? else {
        ensure!(raw.is_none(), "unknown registry alias");
        return Ok(registry::OFFICIAL.into());
    };
    let exp = Experience::parse(&super::read_experience(file)?)?;
    let root = match raw {
        Some(name) => exp.alias(&name)?,
        None => match id {
            Some(id) => {
                ensure!(
                    !exp.sources.contains_key(id) && !exp.unlisted.contains_key(id),
                    "this package has no registry binding"
                );
                exp.root(id)?.unwrap_or("official")
            }
            None => exp.registry.as_deref().unwrap_or("official"),
        },
    };
    Ok(registry::base(root)?.to_string())
}
pub(super) fn bind(doc: &mut DocumentMut, target: &str, name: &str) -> Result<()> {
    if !doc.contains_key("bindings") {
        doc["bindings"] = Item::Table(Table::new());
    }
    ensure!(doc["bindings"].is_table_like(), "invalid registry bindings");
    doc["bindings"][target] = value(name);
    Ok(())
}
pub fn manage(cmd: RegistryCommand) -> Result<()> {
    let _guard = transaction::begin()?;
    let file = experience_file()?.context("run forma init first")?;
    let text = super::read_experience(file)?;
    let exp = Experience::parse(&text)?;
    let mut doc = text
        .parse::<DocumentMut>()
        .map_err(|_| anyhow::anyhow!("invalid experience manifest"))?;
    match cmd {
        RegistryCommand::List => {
            println!("official  {}", registry::OFFICIAL);
            if let Some(default) = exp.registry {
                println!("Default  {}", registry::base(&default)?);
            }
            for (name, url) in exp.registries {
                println!("{name}  {}", registry::base(&url)?);
            }
            for (target, name) in exp.bindings {
                println!("{target} -> {name}");
            }
            return Ok(());
        }
        RegistryCommand::Info { name } => {
            println!("{name}  {}", registry::base(exp.alias(&name)?)?);
            for (target, alias) in exp.bindings {
                if alias == name {
                    println!("{target}");
                }
            }
            return Ok(());
        }
        RegistryCommand::Add { name, url } => {
            namespace(&name)?;
            ensure!(
                name != "official" && !exp.registries.contains_key(&name),
                "registry already exists"
            );
            if !doc.contains_key("registries") {
                doc["registries"] = Item::Table(Table::new());
            }
            doc["registries"][&name] = value(registry::base(&url)?.as_str());
        }
        RegistryCommand::Bind { target, name } => {
            ensure!(
                !exp.bindings.contains_key(&target),
                "binding already exists"
            );
            bind(&mut doc, &target, &name)?;
        }
        RegistryCommand::Unbind { target } => {
            ensure!(exp.bindings.contains_key(&target), "unknown binding");
            doc["bindings"].as_table_like_mut().unwrap().remove(&target);
        }
        RegistryCommand::Remove { name } => {
            ensure!(
                exp.registries.contains_key(&name),
                "unknown or reserved registry"
            );
            ensure!(
                !exp.bindings.values().any(|n| *n == name),
                "registry still bound"
            );
            doc["registries"].as_table_like_mut().unwrap().remove(&name);
        }
    }
    let updated = doc.to_string();
    Experience::parse(&updated)?;
    let mut stage = transaction::Stage::new()?;
    stage.write(file, &updated)?;
    stage.commit()
}
