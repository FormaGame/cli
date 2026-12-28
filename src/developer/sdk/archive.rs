//! Match Python's canonical stored ZIP byte-for-byte. Only read a bounded
//! length from each local record. All paths and offsets come from this reader.
use super::manifest::{Channel, MAX, Manifest, object};
use crate::cache::digest;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

pub type Files = BTreeMap<String, Vec<u8>>;
fn names(channel: Channel) -> Vec<&'static str> {
    let mut files = vec![
        "README.md",
        "VERSION",
        "compatibility/runtime.json",
        "lua/library/forma.lua",
        "schemas/api.json",
        "specs/api.md",
        "specs/runtime.md",
    ];
    match channel {
        Channel::Stable => files.extend([
            "lua/examples/commands.lua",
            "lua/examples/hello.lua",
            "lua/examples/lifecycle.lua",
        ]),
        Channel::Candidate => files.extend([
            "examples/catalog/client/main.lua",
            "examples/catalog/package.toml",
            "examples/experience/experience.toml",
            "examples/shop/client/main.lua",
            "examples/shop/package.toml",
        ]),
    }
    files.sort_unstable();
    files
}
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
    for name in names(m.channel) {
        let header = data.get(offset..offset + 30).context("truncated SDK ZIP")?;
        let len = u32::from_le_bytes(header[22..26].try_into()?) as usize;
        let max = match name {
            "VERSION" => 128,
            "schemas/api.json" => 1 << 20,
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
    let candidate = m.channel == Channel::Candidate;
    ensure!(
        files["VERSION"] == format!("{}\n", m.contract_version).as_bytes(),
        "invalid SDK VERSION"
    );
    let api = object(&files["schemas/api.json"])?;
    ensure!(
        if candidate {
            api["status"] == "candidate"
        } else {
            api.get("status").is_none()
        },
        "SDK API channel mismatch"
    );
    let envs = if candidate {
        vec!["standalone"]
    } else {
        vec!["shared", "client"]
    };
    ensure!(
        object(&files["compatibility/runtime.json"])?
            == serde_json::json!({"version":m.contract_version,"release":m.version,"channel":m.channel,"runtime":m.compatibility.runtime,"lua":"5.4","environments":envs}),
        "SDK runtime metadata mismatch"
    );
    // Sdk::load checks API version, function names and annotations before activation.
    Ok(files)
}
