//! SDK protocol 1. Authenticate the original bytes before decoding any metadata.
use crate::cache::digest;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, UnparsedPublicKey};
use semver::{Version, VersionReq};
use serde::{
    Deserialize, Serialize,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use std::collections::HashSet;

pub const MAX: u64 = 8 * 1024 * 1024;
pub const REPO: &str = "FormaGame/sdk";
const FIXTURE: &str = "b600306cfa76723fdec395e53a9b3d9fdb78b1e2d7a23c32fcbcd2dc6d0c4092";
// Pinned independently from the sdk-release environment. Applies only to
// FormaGame/sdk stable and candidate manifests, never game packages.
const PUBLIC: &str = "pTspD6+ANfMi4ZS5Y9Q/xZe79dk1/eL+k2gyeeEHkmY=";
const REVOKED: &[&str] = &[];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Candidate,
}
impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Candidate => "candidate",
        }
    }
    pub fn contract(self) -> &'static str {
        match self {
            Self::Stable => "0.1.0",
            Self::Candidate => "0.2.0",
        }
    }
}
pub fn release(s: &str) -> Result<(Version, Channel)> {
    ensure!(s.len() <= 96, "SDK version too long");
    let v = Version::parse(s)?;
    ensure!(
        v.build.is_empty() && v.to_string() == s,
        "invalid SDK version"
    );
    let channel = if v.pre.is_empty() {
        Channel::Stable
    } else {
        let n = v.pre.strip_prefix("rc.").context("expected -rc.N")?;
        ensure!(
            !n.is_empty() && !n.starts_with('0') && n.bytes().all(|c| c.is_ascii_digit()),
            "expected positive rc.N"
        );
        Channel::Candidate
    };
    Ok((v, channel))
}
fn core(s: &str) -> Result<Version> {
    let (v, ch) = release(s)?;
    ensure!(ch == Channel::Stable, "expected plain version");
    Ok(v)
}

// serde_json::Value normally overwrites repeated keys. Check every object,
// including untyped nested API descriptions, before constructing a Value.
struct Unique;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: de::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        d.deserialize_any(Unique)
    }
}
impl<'de> Visitor<'de> for Unique {
    type Value = Self;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("unique JSON keys")
    }
    fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> std::result::Result<Self, A::Error> {
        let mut keys = HashSet::new();
        while let Some(k) = a.next_key::<String>()? {
            if !keys.insert(k) {
                return Err(de::Error::custom("duplicate JSON key"));
            }
            a.next_value::<Unique>()?;
        }
        Ok(self)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> std::result::Result<Self, A::Error> {
        while a.next_element::<Unique>()?.is_some() {}
        Ok(self)
    }
    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_i64<E>(self, _: i64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_f64<E>(self, _: f64) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }
    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }
}
pub fn object(bytes: &[u8]) -> Result<serde_json::Value> {
    serde_json::from_slice::<Unique>(bytes)?;
    let v: serde_json::Value = serde_json::from_slice(bytes)?;
    ensure!(v.is_object(), "expected JSON object");
    Ok(v)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    schema: u32,
    algorithm: String,
    key_id: String,
    signature: String,
}
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    schema: u32,
    name: String,
    pub version: String,
    pub contract_version: String,
    pub channel: Channel,
    lua: String,
    pub compatibility: Compatibility,
    pub archive: Archive,
    pub source: Source,
}
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Compatibility {
    pub runtime: String,
    pub cli: String,
}
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    pub filename: String,
    pub sha256: String,
    pub size: u64,
}
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Source {
    repository: String,
    pub commit: String,
    tag: String,
}
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub manifest: Manifest,
    pub manifest_sha256: String,
    pub key_id: String,
}

#[derive(Clone, Copy, Default)]
pub struct Trust {
    #[cfg(test)]
    pub fixtures: bool,
    #[cfg(test)]
    pub revoked: bool,
}
impl Trust {
    pub fn verify(self, version: &str, bytes: &[u8], sig: &[u8]) -> Result<Receipt> {
        ensure!(
            sig.len() <= 1024 && bytes.len() <= 16384,
            "oversized SDK metadata"
        );
        let e: Envelope = serde_json::from_value(object(sig)?)?;
        ensure!(
            e.schema == 1 && e.algorithm == "Ed25519",
            "unsupported signature format"
        );
        let fixture = e.key_id == FIXTURE;
        #[cfg(test)]
        let allow = self.fixtures;
        #[cfg(not(test))]
        let allow = false;
        ensure!(!fixture || allow, "untrusted SDK fixture key");
        let revoked = REVOKED.contains(&e.key_id.as_str());
        #[cfg(test)]
        let revoked = revoked || self.revoked;
        ensure!(!revoked, "revoked SDK key");
        let pin = PUBLIC;
        #[cfg(test)]
        let pin = if fixture {
            "GX9rI+FshTLGq8g4+s1ep4m+DHaykgM0A5v6iz02jWE="
        } else {
            pin
        };
        let key = STANDARD.decode(pin)?;
        ensure!(
            key.len() == 32 && digest(&key) == e.key_id,
            "unknown SDK signing key. Check for a CLI update"
        );
        let signature = STANDARD.decode(&e.signature)?;
        ensure!(
            signature.len() == 64 && STANDARD.encode(&signature) == e.signature,
            "invalid signature encoding"
        );
        UnparsedPublicKey::new(&ED25519, key)
            .verify(bytes, &signature)
            .map_err(|_| anyhow::anyhow!("invalid SDK signature"))?;
        let data = object(bytes)?;
        for field in ["archive", "compatibility", "source"] {
            ensure!(data[field].is_object(), "expected SDK {field} object");
        }
        let m: Manifest = serde_json::from_value(data)?;
        m.validate(version)?;
        Ok(Receipt {
            manifest: m,
            manifest_sha256: digest(bytes),
            key_id: e.key_id,
        })
    }
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
impl Manifest {
    pub fn validate(&self, version: &str) -> Result<()> {
        let (v, ch) = release(version)?;
        ensure!(
            self.schema == 1 && self.name == "forma-sdk" && self.lua == "5.4",
            "unsupported SDK schema or Lua version"
        );
        ensure!(
            self.version == version
                && self.channel == ch
                && self.source.tag == format!("v{version}")
                && self.source.repository == REPO
                && hex(&self.source.commit, 40),
            "SDK release identity mismatch"
        );
        let c = core(&self.contract_version)?;
        ensure!(
            (v.major, v.minor) == (c.major, c.minor)
                && v.patch >= c.patch
                && (ch == Channel::Stable || v.patch == c.patch),
            "SDK release and contract mismatch"
        );
        ensure!(
            self.compatibility.runtime == format!("^{c}"),
            "runtime requirement differs from contract"
        );
        core(
            self.compatibility
                .cli
                .strip_prefix('^')
                .context("expected CLI caret requirement")?,
        )?;
        ensure!(
            self.archive.filename == format!("forma-sdk-{version}.zip")
                && hex(&self.archive.sha256, 64)
                && (1..=MAX).contains(&self.archive.size),
            "invalid signed archive metadata"
        );
        Ok(())
    }
    pub fn compatible(&self, target: Option<&Version>) -> Result<bool> {
        let supported = self.channel.contract();
        let runtime = Version::parse(supported)?;
        Ok(self.contract_version == supported
            && VersionReq::parse(&self.compatibility.runtime)?.matches(target.unwrap_or(&runtime))
            && VersionReq::parse(&self.compatibility.cli)?
                .matches(&Version::parse(env!("CARGO_PKG_VERSION"))?))
    }
}
