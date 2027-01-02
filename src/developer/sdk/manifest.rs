//! SDK protocol 1. Authenticate the original bytes before decoding any metadata.
use crate::cache::digest;
use anyhow::{Result, ensure};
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
pub(crate) const FIXTURE: &str = "b600306cfa76723fdec395e53a9b3d9fdb78b1e2d7a23c32fcbcd2dc6d0c4092";
// Pinned independently from the sdk-release environment. Applies only to
// FormaGame/sdk 1.0.0 manifests, never game packages.
pub(crate) const PUBLIC: &str = "pTspD6+ANfMi4ZS5Y9Q/xZe79dk1/eL+k2gyeeEHkmY=";
const REVOKED: &[&str] = &[];

pub const VERSION: &str = "1.0.0";
pub const COMMIT: &str = "428e49afaa91c4aca8e7aeafe2b2f513f767ea7c";
pub const ARCHIVE_SIZE: u64 = 6_950_048;
pub const ZIP_HASH: &str = "982e3f8252a3f80051a78258d583f4d6f3e35e041b85e1fd6b33f113685c3842";
pub const FINGERPRINT: &str = "9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5";
pub fn release(s: &str) -> Result<Version> {
    ensure!(
        s == VERSION,
        "Forma Framework requires SDK 1.0.0. Migrate in a separate workspace and preserve the old lock"
    );
    Ok(Version::parse(s)?)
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
    channel: String,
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
        ensure!(
            m.source.tag == "v1.0.0" || fixture && allow && m.source.tag.is_empty(),
            "unsigned SDK release identity"
        );
        Ok(Receipt {
            manifest: m,
            manifest_sha256: digest(bytes),
            key_id: e.key_id,
        })
    }
}
impl Manifest {
    pub fn validate(&self, version: &str) -> Result<()> {
        release(version)?;
        ensure!(
            self.schema == 1
                && self.name == "forma-sdk"
                && self.lua == "5.4"
                && self.channel == "stable",
            "unsupported distribution metadata"
        );
        ensure!(
            self.version == version
                && self.contract_version == VERSION
                && self.source.repository == REPO
                && self.source.commit == COMMIT
                && matches!(self.source.tag.as_str(), "" | "v1.0.0"),
            "SDK revision differs from the reviewed Framework lock"
        );
        ensure!(
            self.compatibility.runtime == "^1.0.0" && self.compatibility.cli == "^1.0.0",
            "invalid Framework ranges"
        );
        ensure!(
            self.archive.filename == "forma-sdk-1.0.0.zip"
                && self.archive.sha256 == ZIP_HASH
                && self.archive.size == ARCHIVE_SIZE,
            "SDK archive differs from 09D receipt"
        );
        Ok(())
    }
    pub fn compatible(&self, target: Option<&Version>) -> Result<bool> {
        Ok(VersionReq::parse(&self.compatibility.runtime)?
            .matches(target.unwrap_or(&Version::parse(VERSION)?))
            && VersionReq::parse(&self.compatibility.cli)?
                .matches(&Version::parse(env!("CARGO_PKG_VERSION"))?))
    }
}
