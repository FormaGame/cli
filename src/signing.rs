//! Detached, domain-separated Ed25519 signatures over canonical Forma archives.
use crate::{archive::Project, cache};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    rand::SystemRandom,
    signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

#[derive(clap::Subcommand)]
pub enum Command {
    /// Generate a local Ed25519 test key pair in a new private directory
    Keygen { directory: PathBuf },
    /// Sign a local .forma archive and write a new .forma.sig sidecar
    Sign {
        archive: PathBuf,
        #[arg(long)]
        key: PathBuf,
    },
    /// Verify an archive against an explicitly trusted public key
    Verify {
        archive: PathBuf,
        #[arg(long)]
        public_key: PathBuf,
        #[arg(long)]
        signature: Option<PathBuf>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Signature {
    schema: u32,
    algorithm: String,
    key_id: String,
    signature: String,
}

pub(crate) fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= limit,
        "expected bounded regular file"
    );
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "file too large");
    Ok(data)
}

fn message(project: &Project, bytes: &[u8]) -> String {
    let m = project.manifest();
    format!(
        "forma.artifact.v1\n{}\n{}\n{}\n{}\n{}\n",
        m.package.id,
        m.package.version,
        m.artifact_role.as_deref().unwrap_or("full"),
        bytes.len(),
        cache::digest(bytes)
    )
}
fn sidecar(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".sig");
    name.into()
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().context("missing directory")?)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)?;
    Ok(())
}

impl Signature {
    pub(crate) fn verify(&self, public: &[u8], project: &Project, bytes: &[u8]) -> Result<()> {
        ensure!(
            self.schema == 1
                && self.algorithm == "Ed25519"
                && public.len() == 32
                && self.key_id == cache::digest(public),
            "unsupported signature or untrusted signing key"
        );
        let signature = STANDARD
            .decode(&self.signature)
            .context("invalid signature encoding")?;
        UnparsedPublicKey::new(&ED25519, public)
            .verify(message(project, bytes).as_bytes(), &signature)
            .map_err(|_| anyhow::anyhow!("artifact signature verification failed"))
    }
}

impl Command {
    pub fn run(self) -> Result<()> {
        match self {
            Self::Keygen { directory } => {
                let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                    .map_err(|_| anyhow::anyhow!("key generation failed"))?;
                let pair = Ed25519KeyPair::from_pkcs8(doc.as_ref())
                    .map_err(|_| anyhow::anyhow!("invalid generated key"))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    fs::DirBuilder::new().mode(0o700).create(&directory)?;
                }
                #[cfg(not(unix))]
                fs::create_dir(&directory)?;
                write_new(&directory.join("signing.key"), doc.as_ref())?;
                write_new(&directory.join("signing.pub"), pair.public_key().as_ref())?;
                println!("Ed25519 key {}", cache::digest(pair.public_key().as_ref()));
            }
            Self::Sign { archive, key } => {
                let bytes = read(&archive, cache::ARCHIVE)?;
                let project = Project::inspect_bytes(&bytes)?;
                project.check_distribution_secrets()?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    ensure!(
                        key.symlink_metadata()?.permissions().mode() & 0o077 == 0,
                        "private key must be owner-only"
                    );
                }
                let secret = Zeroizing::new(read(&key, 4096)?);
                let pair = Ed25519KeyPair::from_pkcs8(&secret)
                    .map_err(|_| anyhow::anyhow!("invalid signing key"))?;
                let sig = Signature {
                    schema: 1,
                    algorithm: "Ed25519".into(),
                    key_id: cache::digest(pair.public_key().as_ref()),
                    signature: STANDARD
                        .encode(pair.sign(message(&project, &bytes).as_bytes()).as_ref()),
                };
                let path = sidecar(&archive);
                write_new(&path, &serde_json::to_vec_pretty(&sig)?)?;
                println!("Signed {} with {}", path.display(), sig.key_id);
            }
            Self::Verify {
                archive,
                public_key,
                signature,
            } => {
                let bytes = read(&archive, cache::ARCHIVE)?;
                let project = Project::inspect_bytes(&bytes)?;
                let sig: Signature = serde_json::from_slice(&read(
                    &signature.unwrap_or_else(|| sidecar(&archive)),
                    4096,
                )?)?;
                sig.verify(&read(&public_key, 32)?, &project, &bytes)?;
                println!("Verified Ed25519 signature from {}", sig.key_id);
            }
        }
        Ok(())
    }
}
