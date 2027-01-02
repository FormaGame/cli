//! Match Python's canonical stored ZIP byte-for-byte. Only read a bounded
//! length from each local record. All paths and offsets come from this reader.
use super::manifest::{self, MAX, Manifest, object};
use crate::cache::digest;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

pub type Files = BTreeMap<String, Vec<u8>>;
pub const NAMES: [&str; 118] = [
    "README.md",
    "VERSION",
    "compatibility/fingerprint.sha256",
    "compatibility/runtime.json",
    "compatibility/server.json",
    "conformance/cases.json",
    "descriptors/bindings.json",
    "descriptors/packs.json",
    "descriptors/properties.json",
    "descriptors/registry.json",
    "descriptors/runtime.json",
    "descriptors/semantics.json",
    "descriptors/server.json",
    "descriptors/work-packages.json",
    "examples/first-project/experience.toml",
    "examples/first-project/packages/hello/client/main.lua",
    "examples/first-project/packages/hello/package.toml",
    "fixtures/boundaries.json",
    "fixtures/consent.json",
    "fixtures/ids.json",
    "fixtures/path-map.json",
    "fixtures/property-values.json",
    "fixtures/reconciliation.json",
    "fixtures/scenarios.json",
    "fixtures/server/admission.json",
    "fixtures/server/artifact.json",
    "fixtures/server/artifact.sig",
    "fixtures/server/client.forma.b64",
    "fixtures/server/content.json",
    "fixtures/server/content.sig",
    "fixtures/server/control.json",
    "fixtures/server/deployment/chat.json",
    "fixtures/server/deployment/clothing.json",
    "fixtures/server/deployment/environment.json",
    "fixtures/server/deployment/existing.json",
    "fixtures/server/deployment/greybox.json",
    "fixtures/server/deployment/inventory.json",
    "fixtures/server/deployment/localDevelopment.json",
    "fixtures/server/deployment/multiple.json",
    "fixtures/server/deployment/plan.json",
    "fixtures/server/deployment/progress.json",
    "fixtures/server/deployment/recipe.json",
    "fixtures/server/deployment/rejected.json",
    "fixtures/server/deployment/remote.json",
    "fixtures/server/deployment/remote.sig",
    "fixtures/server/deployment/result.json",
    "fixtures/server/deployment/settings.json",
    "fixtures/server/deployment/transaction.json",
    "fixtures/server/deployment/voting.lock",
    "fixtures/server/greybox/server.toml",
    "fixtures/server/invalid-identity.toml",
    "fixtures/server/invalid.json",
    "fixtures/server/maintenance.json",
    "fixtures/server/moderation.json",
    "fixtures/server/providers.json",
    "fixtures/server/publisher.json",
    "fixtures/server/publisher.sig",
    "fixtures/server/server.zip.b64",
    "fixtures/server/two-player/experience/experience.toml",
    "fixtures/server/two-player/experience/forma.lock",
    "fixtures/server/two-player/experience/packages/echo/client/main.lua",
    "fixtures/server/two-player/experience/packages/echo/package.toml",
    "fixtures/server/two-player/experience/packages/echo/server/main.lua",
    "fixtures/server/two-player/experience/packages/echo/shared/topic.lua",
    "fixtures/server/two-player/experience/resources/demo.echo/client/main.lua",
    "fixtures/server/two-player/experience/resources/demo.echo/package.toml",
    "fixtures/server/two-player/experience/resources/demo.echo/server/main.lua",
    "fixtures/server/two-player/experience/resources/demo.echo/shared/topic.lua",
    "fixtures/server/two-player/operator/access.json",
    "fixtures/server/two-player/operator/config/demo.echo/rules.json",
    "fixtures/server/two-player/operator/config/demo.echo/server.json",
    "fixtures/server/two-player/operator/network.json",
    "fixtures/server/two-player/operator/security.json",
    "fixtures/server/two-player/operator/selection.json",
    "fixtures/server/two-player/server.toml",
    "fixtures/server/verified/server.toml",
    "handoffs/claude-code.md",
    "handoffs/cli-integration.md",
    "handoffs/foundation.md",
    "handoffs/framework.md",
    "handoffs/security.md",
    "handoffs/server-consumers.json",
    "lua/forma_math.lua",
    "lua/library/forma.lua",
    "protocols/development/v1/README.md",
    "protocols/development/v2/README.md",
    "protocols/diagnostics.schema.json",
    "protocols/message.schema.json",
    "schemas/api.json",
    "schemas/consent.schema.json",
    "schemas/permissions.schema.json",
    "schemas/security.schema.json",
    "schemas/server/access.schema.json",
    "schemas/server/artifact.schema.json",
    "schemas/server/content.schema.json",
    "schemas/server/control.schema.json",
    "schemas/server/discovery.schema.json",
    "schemas/server/inventory.schema.json",
    "schemas/server/localDevelopment.schema.json",
    "schemas/server/moderation.schema.json",
    "schemas/server/network.schema.json",
    "schemas/server/plan.schema.json",
    "schemas/server/progress.schema.json",
    "schemas/server/providers.schema.json",
    "schemas/server/publisher.schema.json",
    "schemas/server/recipe.schema.json",
    "schemas/server/result.schema.json",
    "schemas/server/server.schema.json",
    "schemas/server/settings.schema.json",
    "specs/admission.md",
    "specs/api.md",
    "specs/deployment.md",
    "specs/migration.md",
    "specs/runtime.md",
    "specs/server.md",
    "specs/simulation.md",
    "webui/forma.d.ts",
    "webui/methods.json",
];
pub fn unpack(m: &Manifest, data: &[u8]) -> Result<Files> {
    ensure!(
        data.len() as u64 == m.archive.size
            && m.archive.size <= MAX
            && digest(data) == m.archive.sha256,
        "SDK archive size or checksum mismatch"
    );
    let mut files = Files::new();
    let mut offset = 0;
    let mut central = Vec::new();
    for name in NAMES {
        let header = data.get(offset..offset + 30).context("truncated SDK ZIP")?;
        let len = u32::from_le_bytes(header[22..26].try_into()?) as usize;
        let max = match name {
            "VERSION" => 128,
            _ => 4 << 20,
        };
        ensure!((1..=max).contains(&len), "invalid SDK entry length");
        let start = offset + 30 + name.len();
        let body = data
            .get(start..start + len)
            .context("truncated SDK entry")?;
        // Shared local/central fields from version-needed through extra length.
        let mut fields = vec![20, 0, 0, 0, 0, 0, 0, 0, 33, 0];
        fields.extend(crc32fast::hash(body).to_le_bytes());
        fields.extend((len as u32).to_le_bytes().repeat(2));
        fields.extend((name.len() as u16).to_le_bytes());
        fields.extend([0, 0]);
        ensure!(
            &header[..4] == b"PK\x03\x04"
                && header[4..] == fields
                && &data[offset + 30..start] == name.as_bytes(),
            "noncanonical SDK ZIP entry, expected {name}"
        );
        central.extend(b"PK\x01\x02\x14\x03");
        central.extend(fields);
        central.extend([0; 6]);
        central.extend((0o100644u32 << 16).to_le_bytes());
        central.extend((offset as u32).to_le_bytes());
        central.extend(name.as_bytes());
        offset = start + len;
        ensure!(
            !body.starts_with(b"\xef\xbb\xbf") && !std::str::from_utf8(body)?.contains('\r'),
            "expected UTF-8 LF in {name}"
        );
        files.insert(name.to_owned(), body.to_vec());
    }
    let size = central.len() as u32;
    central.extend(b"PK\x05\x06\0\0\0\0");
    central.extend((files.len() as u16).to_le_bytes().repeat(2));
    central.extend(size.to_le_bytes());
    central.extend((offset as u32).to_le_bytes());
    central.extend([0, 0]);
    ensure!(
        data[offset..] == central,
        "invalid SDK ZIP directory or trailing data"
    );
    verify_contract(
        |n| Ok(files.get(n).context("missing SDK descriptor")?.clone()),
        false,
    )?;
    Ok(files)
}

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::Path;

// SDK 09D-lock.json publicDescriptors and contractSources, keyed by normalized name.
const PUBLIC: [(&str, &str, &str); 31] = [
    ("api", "schemas/api.json", "contract/v1/generated/api.json"),
    (
        "bindings",
        "descriptors/bindings.json",
        "contract/v1/generated/bindings.json",
    ),
    (
        "bridge",
        "webui/methods.json",
        "contract/v1/bridge/methods.json",
    ),
    (
        "consent",
        "schemas/consent.schema.json",
        "schemas/consent.schema.json",
    ),
    (
        "development",
        "protocols/message.schema.json",
        "protocols/development/v1/message.schema.json",
    ),
    (
        "diagnostics",
        "protocols/diagnostics.schema.json",
        "protocols/development/v1/diagnostics.schema.json",
    ),
    (
        "packs",
        "descriptors/packs.json",
        "contract/v1/handoffs/official-packs-interfaces.json",
    ),
    (
        "permissions",
        "schemas/permissions.schema.json",
        "schemas/permissions.schema.json",
    ),
    (
        "properties",
        "descriptors/properties.json",
        "contract/v1/generated/properties.json",
    ),
    (
        "registry",
        "descriptors/registry.json",
        "contract/v1/generated/registry.json",
    ),
    (
        "runtime",
        "descriptors/runtime.json",
        "contract/v1/generated/runtime.json",
    ),
    (
        "security",
        "schemas/security.schema.json",
        "schemas/security.schema.json",
    ),
    (
        "semantics",
        "descriptors/semantics.json",
        "contract/v1/semantics.json",
    ),
    (
        "server.access",
        "schemas/server/access.schema.json",
        "schemas/server/access.schema.json",
    ),
    (
        "server.artifact",
        "schemas/server/artifact.schema.json",
        "schemas/server/artifact.schema.json",
    ),
    (
        "server.content",
        "schemas/server/content.schema.json",
        "schemas/server/content.schema.json",
    ),
    (
        "server.control",
        "schemas/server/control.schema.json",
        "schemas/server/control.schema.json",
    ),
    (
        "server.discovery",
        "schemas/server/discovery.schema.json",
        "schemas/server/discovery.schema.json",
    ),
    (
        "server.inventory",
        "schemas/server/inventory.schema.json",
        "schemas/server/inventory.schema.json",
    ),
    (
        "server.localDevelopment",
        "schemas/server/localDevelopment.schema.json",
        "schemas/server/localDevelopment.schema.json",
    ),
    (
        "server.moderation",
        "schemas/server/moderation.schema.json",
        "schemas/server/moderation.schema.json",
    ),
    (
        "server.network",
        "schemas/server/network.schema.json",
        "schemas/server/network.schema.json",
    ),
    (
        "server.plan",
        "schemas/server/plan.schema.json",
        "schemas/server/plan.schema.json",
    ),
    (
        "server.progress",
        "schemas/server/progress.schema.json",
        "schemas/server/progress.schema.json",
    ),
    (
        "server.providers",
        "schemas/server/providers.schema.json",
        "schemas/server/providers.schema.json",
    ),
    (
        "server.publisher",
        "schemas/server/publisher.schema.json",
        "schemas/server/publisher.schema.json",
    ),
    (
        "server.recipe",
        "schemas/server/recipe.schema.json",
        "schemas/server/recipe.schema.json",
    ),
    (
        "server.result",
        "schemas/server/result.schema.json",
        "schemas/server/result.schema.json",
    ),
    (
        "server.server",
        "schemas/server/server.schema.json",
        "schemas/server/server.schema.json",
    ),
    (
        "server.settings",
        "schemas/server/settings.schema.json",
        "schemas/server/settings.schema.json",
    ),
    (
        "serverRules",
        "descriptors/server.json",
        "contract/v1/server/rules.json",
    ),
];
fn normalize(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(normalize),
        Value::Object(map) => {
            map.retain(|k, v| {
                !(matches!(
                    k.as_str(),
                    "evidence"
                        | "nativeStatus"
                        | "mismatch"
                        | "tests"
                        | "acceptance"
                        | "rejection"
                        | "example"
                        | "positiveTest"
                        | "negativeTest"
                        | "instructions"
                        | "consumerCall"
                        | "exampleConsumer"
                ) || k == "policy" && v.as_str().is_some_and(|s| s.starts_with("../handoffs/")))
            });
            map.values_mut().for_each(normalize);
        }
        _ => {}
    }
}
pub fn verify_contract(read: impl Fn(&str) -> Result<Vec<u8>>, source: bool) -> Result<()> {
    let mut docs = BTreeMap::new();
    for (key, dist, src) in PUBLIC {
        let mut v = object(&read(if source { src } else { dist })?)?;
        if source && key == "bindings" {
            v["types"] = Value::from("../schemas/api.json");
        }
        normalize(&mut v);
        docs.insert(key, v);
    }
    let hash = digest(&serde_json::to_vec(&docs)?);
    ensure!(
        hash == manifest::FINGERPRINT,
        "Framework descriptor fingerprint mismatch ({hash})"
    );
    ensure!(
        read("compatibility/fingerprint.sha256")? == format!("{hash}\n").as_bytes(),
        "wrong SDK fingerprint file"
    );
    ensure!(
        object(&read("compatibility/server.json")?)?
            == serde_json::json!({
                "framework":manifest::VERSION,"fingerprint":hash,"management":1,"profile":1,
                "network":1,"artifact":1,"content":1,"manifest":1,"lock":1,
                "schemas":["access", "artifact", "content", "control", "discovery", "inventory", "localDevelopment", "moderation", "network", "plan", "progress", "providers", "publisher", "recipe", "result", "server", "settings"],
                "runtimeEvidenceRequired":true
            }),
        "Framework server compatibility metadata mismatch"
    );
    let envs = serde_json::json!(["standalone", "client", "server"]);
    ensure!(
        docs["api"]["environments"] == envs
            && object(&read("compatibility/runtime.json")?)?
                == serde_json::json!({"version":"1.0.0","runtime":"^1.0.0","lua":"5.4","environments":envs,"fingerprint":hash}),
        "Framework runtime metadata mismatch"
    );
    Ok(())
}
pub fn file(root: &Path, n: &str) -> Result<Vec<u8>> {
    let mut path = root.to_path_buf();
    for segment in n.split('/') {
        path.push(segment);
        ensure!(super::store::safe(&path)?, "missing SDK {n}");
    }
    crate::signing::read(&path, 4 << 20)
}
pub fn verify_tree(root: &Path) -> Result<()> {
    // SHA256(concat(raw SHA256 of each sorted 09D ZIP payload)). This
    // independent pin covers even the files outside the contract fingerprint.
    for entry in walkdir::WalkDir::new(root).follow_root_links(false) {
        let entry = entry?;
        let path = entry.path();
        ensure!(super::store::safe(path)?, "missing SDK entry");
        let relative = path
            .strip_prefix(root)?
            .to_str()
            .context("invalid SDK path")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        if entry.file_type().is_dir() {
            ensure!(
                relative.is_empty() || NAMES.iter().any(|n| n.starts_with(&format!("{relative}/"))),
                "unexpected SDK directory"
            );
        } else {
            ensure!(
                entry.file_type().is_file() && NAMES.contains(&relative.as_str()),
                "unexpected SDK file"
            );
        }
    }
    let mut h = Sha256::new();
    for n in NAMES {
        h.update(Sha256::digest(file(root, n)?));
    }
    ensure!(
        format!("{:x}", h.finalize())
            == "99360ba3ecc064ec7ab98f322d4e2bc76a62b83accdc218a4703468dcba9b8e7",
        "SDK contents differ from the reviewed 09D archive"
    );
    Ok(())
}
