use super::*;
use crate::manifest::Scripts;
use serde::Serialize;

impl Project {
    pub(crate) fn check_distribution_secrets(&self) -> Result<()> {
        for (name, bytes) in self.entries() {
            let file = name.rsplit('/').next().unwrap().to_ascii_lowercase();
            let sensitive = matches!(
                file.as_str(),
                "id_ecdsa"
                    | "id_dsa"
                    | "auth.json"
                    | "token.json"
                    | "service-account.json"
                    | "experience.toml"
                    | "forma.toml"
            ) || [
                "PRIVATE KEY-----",
                "ghp_",
                "github_pat_",
                "gho_",
                "forma_mock_",
                "forma_pat_",
                "Bearer ",
            ]
            .iter()
            .any(|marker| bytes.windows(marker.len()).any(|w| w == marker.as_bytes()));
            ensure!(
                !sensitive,
                "potential credential or private configuration in {name}"
            );
        }
        Ok(())
    }

    pub fn build_split(&self, root: &Path) -> Result<Vec<String>> {
        ensure!(
            self.manifest.artifact_role.is_none(),
            "expected a full source package"
        );
        self.check_distribution_secrets()?;
        let mut parts = vec![];
        for role in ["client", "server"] {
            let files = self.projected_files(role)?;
            let part = Self::checked(manifest::parse(&files[MANIFEST])?, files)?;
            part.check_distribution_secrets()?;
            parts.push(part);
        }
        let mut results = vec![self.build(root)?];
        for part in parts {
            results.push(part.build(root)?);
        }
        Ok(results)
    }

    // Rebuild the manifest from an allowlist. Comments, opposite-role paths,
    // source globs and optional descriptive metadata stay in the full archive.
    pub(super) fn projected_files(&self, role: &str) -> Result<Entries> {
        let m = &self.manifest;
        let mut scripts = Scripts::default();
        let mut distribution = Scripts::default();
        let mut files = Entries::new();
        for (group, source, assets, dest, selected) in [
            (
                "client",
                &m.scripts.client,
                &m.distribution.client,
                &mut scripts.client,
                &mut distribution.client,
            ),
            (
                "server",
                &m.scripts.server,
                &m.distribution.server,
                &mut scripts.server,
                &mut distribution.server,
            ),
            (
                "shared",
                &m.scripts.shared,
                &m.distribution.shared,
                &mut scripts.shared,
                &mut distribution.shared,
            ),
        ] {
            if group != role && group != "shared" {
                continue;
            }
            for (name, is_asset) in source
                .iter()
                .map(|n| (n, false))
                .chain(assets.iter().map(|n| (n, true)))
            {
                manifest::safe_path(name)?;
                if role == "client" {
                    ensure!(
                        !name.split('/').any(|part| ["server", "private", ".private"]
                            .iter()
                            .any(|dir| part.eq_ignore_ascii_case(dir))),
                        "server or private path in client distribution: {name}"
                    );
                }
                ensure!(
                    name.starts_with(&format!("{group}/"))
                        || (group == "client" && name.starts_with("ui/") && is_asset),
                    "file outside its distribution root: {name}"
                );
                if is_asset {
                    let ext = name
                        .rsplit('.')
                        .next()
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    ensure!(
                        matches!(
                            ext.as_str(),
                            "png"
                                | "jpg"
                                | "jpeg"
                                | "webp"
                                | "ogg"
                                | "wav"
                                | "css"
                                | "html"
                                | "js"
                                | "woff2"
                                | "uasset"
                                | "uexp"
                                | "ubulk"
                        ),
                        "unsupported distribution asset: {name}"
                    );
                }
                let data = self
                    .files
                    .get(name)
                    .with_context(|| format!("missing distribution file {name}"))?;
                ensure!(
                    files.insert(name.clone(), data.clone()).is_none(),
                    "duplicate distribution file"
                );
            }
            dest.clone_from(source);
            selected.clone_from(assets);
        }
        let p = &m.package;
        let manifest = Projection {
            schema: 1,
            artifact_role: role,
            package: Header {
                id: &p.id,
                name: &p.name,
                version: &p.version,
                kind: &p.kind,
                runtime: p.runtime.as_deref(),
                capabilities: &p.capabilities,
            },
            scripts,
            distribution,
            dependencies: &m.dependencies,
            files: Included {
                include: files
                    .keys()
                    .map(|name| glob::Pattern::escape(name))
                    .collect(),
            },
        };
        let data = toml::to_string(&manifest)?.into_bytes();
        ensure!(
            data.len() <= 256 * 1024
                && files.values().map(Vec::len).sum::<usize>() + data.len() <= LIMIT as usize,
            "role archive exceeds limits"
        );
        files.insert(MANIFEST.into(), data);
        Ok(files)
    }
}

#[derive(Serialize)]
struct Projection<'a> {
    schema: u32,
    artifact_role: &'a str,
    package: Header<'a>,
    scripts: Scripts,
    distribution: Scripts,
    dependencies: &'a BTreeMap<String, String>,
    files: Included,
}
#[derive(Serialize)]
struct Header<'a> {
    id: &'a str,
    name: &'a str,
    version: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    runtime: Option<&'a str>,
    capabilities: &'a [String],
}
#[derive(Serialize)]
struct Included {
    include: Vec<String>,
}
