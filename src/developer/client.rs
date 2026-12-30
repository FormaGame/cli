//! Machine-local install inventory. Never resolve a path from an experience.
use super::{sdk, session};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::File,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    schema: u32,
    clients: Vec<Build>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Build {
    executable: PathBuf,
    sha256: String,
    contract: String,
    fingerprint: String,
    role: String,
    build: String,
    ipc: Vec<u8>,
    diagnostics: Option<String>,
    diagnostics_sha256: Option<String>,
}
pub struct Client {
    pub exe: PathBuf,
    pub ipc: u8,
    pub extra: bool,
    #[cfg(windows)]
    _image: File,
}
fn digest(file: &mut File) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
fn validate(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "expected absolute client path");
    let exe = path
        .canonicalize()
        .context("stale client path. Reinstall or select a valid executable")?;
    ensure!(exe.is_file(), "expected client executable");
    #[cfg(windows)]
    ensure!(
        exe.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
        "expected Windows executable"
    );
    #[cfg(unix)]
    {
        use std::{io::Read, os::unix::fs::PermissionsExt};
        let mut header = [0; 4];
        File::open(&exe)?.read_exact(&mut header)?;
        let native = if cfg!(target_os = "macos") {
            matches!(
                u32::from_be_bytes(header),
                0xfeedfacf | 0xcffaedfe | 0xcafebabe | 0xcafebabf
            )
        } else {
            &header == b"\x7fELF"
        };
        ensure!(
            (native || header.starts_with(b"#!"))
                && exe.metadata()?.permissions().mode() & 0o111 != 0,
            "client is not executable on this platform"
        );
    }
    Ok(exe)
}
fn inventory(path: &Path) -> Result<Vec<Build>> {
    if !sdk::store::safe(path)? {
        return Ok(vec![]);
    }
    let data = crate::signing::read(path, 128 << 10)?;
    let i: Inventory = serde_json::from_value(sdk::manifest::object(&data)?)
        .context("invalid trusted clients.json")?;
    ensure!(i.schema == 1, "incompatible client inventory schema");
    Ok(i.clients)
}
fn selected(path: Option<PathBuf>) -> Result<Option<PathBuf>> {
    if let Some(p) = path {
        return Ok(Some(validate(&p)?));
    }
    let p = sdk::configured_client()?.or_else(|| env::var_os("FORMA_CLIENT").map(PathBuf::from));
    p.map(|p| validate(&p)).transpose()
}
pub fn manual(path: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(p) = selected(path)? {
        return Ok(p);
    }
    Ok(resolve(None)?.exe)
}
pub fn resolve(path: Option<PathBuf>) -> Result<Client> {
    let selected = selected(path)?;
    let entries = inventory(&sdk::location()?.join("clients.json"))?;
    resolve_from(entries, selected, &env::current_dir()?.canonicalize()?)
}
fn resolve_from(
    mut entries: Vec<Build>,
    selected: Option<PathBuf>,
    project: &Path,
) -> Result<Client> {
    if let Some(raw) = selected {
        entries.retain(|b| {
            let Ok(p) = b.executable.canonicalize() else {
                return false;
            };
            p == raw
                || raw
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case("Forma.exe"))
                    && raw.parent().is_some_and(|root| {
                        p.parent() == Some(root.join("Forma/Binaries/Win64").as_path())
                    })
        });
    }
    ensure!(
        !entries.is_empty(),
        "no matching trusted Framework client. Install a reviewed client profile in framework-1/clients.json"
    );
    ensure!(
        entries.len() == 1,
        "ambiguous client installations. Choose one with --client"
    );
    let b = entries.pop().unwrap();
    ensure!(
        b.role == "standalone"
            && b.contract == sdk::manifest::VERSION
            && b.fingerprint == sdk::manifest::FINGERPRINT,
        "incompatible client role, contract or SDK fingerprint"
    );
    ensure!(
        matches!(b.build.as_str(), "development" | "shipping"),
        "unsupported developer build"
    );
    let exe = validate(&b.executable)?;
    ensure!(
        !exe.starts_with(project),
        "cannot launch a client inside this experience"
    );
    #[cfg(windows)]
    {
        let expected = if b.build == "development" {
            "Forma.exe"
        } else {
            "Forma-Win64-Shipping.exe"
        };
        ensure!(
            exe.ends_with(Path::new("Forma/Binaries/Win64").join(expected)),
            "expected verified inner executable under Forma/Binaries/Win64"
        );
    }
    let ipc = b
        .ipc
        .into_iter()
        .filter(|v| matches!(v, 1 | 2))
        .max()
        .context("no shared developer protocol")?;
    let extra = b.diagnostics.is_some() || b.diagnostics_sha256.is_some();
    ensure!(
        !extra
            || (ipc == 2
                && b.diagnostics.as_deref() == Some(session::PROFILE)
                && b.diagnostics_sha256.as_deref() == Some(session::SCHEMA)),
        "incompatible diagnostic negotiation"
    );
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    let mut image = options.open(&exe)?;
    ensure!(
        digest(&mut image)? == b.sha256,
        "stale client executable digest. Refresh trusted installation metadata"
    );
    Ok(Client {
        exe,
        ipc,
        extra,
        #[cfg(windows)]
        _image: image,
    })
}
pub fn diagnosis() -> Result<String> {
    let c = resolve(None)?;
    Ok(format!(
        "standalone client verified · IPC {} · {} · {}",
        c.ipc,
        if c.extra { session::PROFILE } else { "base" },
        if cfg!(windows) {
            "native readiness requires forma dev"
        } else {
            "manual launch only on this platform"
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_unique_reviewed_standalone_binary() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("Game ë/Forma/Binaries/Win64/Forma.exe");
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::copy(env::current_exe()?, &path)?;
        let exe = validate(&path)?;
        let hash = digest(&mut File::open(&exe)?)?;
        let build = || Build {
            executable: exe.clone(),
            sha256: hash.clone(),
            contract: "1.0.0".into(),
            fingerprint: sdk::manifest::FINGERPRINT.into(),
            role: "standalone".into(),
            build: "development".into(),
            ipc: vec![1, 2],
            diagnostics: None,
            diagnostics_sha256: None,
        };
        let project = tmp.path().join("game");
        let resolve = |entries| resolve_from(entries, None, &project);
        assert!(resolve(vec![]).is_err());
        assert!(resolve(vec![build(), build()]).is_err());
        for bad in [
            Build {
                sha256: "0".repeat(64),
                ..build()
            },
            Build {
                role: "server".into(),
                ..build()
            },
            Build {
                ipc: vec![3],
                ..build()
            },
            Build {
                contract: "2.0.0".into(),
                ..build()
            },
            Build {
                diagnostics: Some(session::PROFILE.into()),
                ..build()
            },
            Build {
                executable: project.join("missing"),
                ..build()
            },
        ] {
            assert!(resolve(vec![bad]).is_err());
        }
        assert_eq!(
            resolve_from(
                vec![build()],
                Some(exe.ancestors().nth(4).unwrap().join("Forma.exe")),
                &project
            )?
            .ipc,
            2
        );
        assert!(resolve_from(vec![build()], None, exe.parent().unwrap()).is_err());
        Ok(())
    }
}
