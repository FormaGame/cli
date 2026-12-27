//! A direct archive is usable only with an independently supplied digest.
use crate::{
    archive::Project,
    cache::{self, Cache},
    transport,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Archive {
    pub url: String,
    pub sha256: String,
}

pub(super) fn read_entries<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<std::collections::BTreeMap<String, Archive>, D::Error> {
    let entries = std::collections::BTreeMap::<String, toml::Table>::deserialize(d)?;
    entries
        .into_iter()
        .map(|(id, table)| Ok((id, table.try_into().map_err(serde::de::Error::custom)?)))
        .collect()
}

impl Archive {
    pub fn validate(&self) -> Result<()> {
        let url = transport::url(&self.url)?;
        ensure!(
            url.path().ends_with(".forma") && cache::valid(&self.sha256),
            "expected a .forma URL and lowercase SHA-256"
        );
        Ok(())
    }
    pub fn project(&self, offline: bool) -> Result<Project> {
        self.validate()?;
        let cache = Cache::open()?;
        let cached = cache.read(&self.sha256, false);
        let downloaded = cached.is_err();
        let bytes = match cached {
            Ok(data) => data,
            Err(e) if offline => {
                return Err(e).context("verified unlisted archive unavailable offline");
            }
            Err(_) => {
                let url = transport::url(&self.url)?;
                transport::Http::new(url.clone()).get(url, cache::ARCHIVE, true)?
            }
        };
        ensure!(
            cache::digest(&bytes) == self.sha256,
            "unlisted archive checksum mismatch"
        );
        let project = Project::inspect_bytes(&bytes)?;
        ensure!(
            project.manifest().artifact_role.is_none(),
            "expected a full archive"
        );
        if downloaded {
            cache.put(&self.sha256, &bytes, false)?;
        }
        Ok(project)
    }
}
