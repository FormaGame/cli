//! Machine-local trusted client inventory and local engineering registration.
//! Never resolve or trust client metadata from an experience directory.
use super::{sdk, session};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

const MAX_INVENTORY_BYTES: u64 = 128 << 10;
const MAX_RECEIPT_BYTES: u64 = 4 << 20;
const REVIEWED_CLIENT_COMMIT: &str = "08757854380862f5a2c98fd50dee0f594668a987";
const REVIEWED_ENGINE: &str = "5.8.4-58902052+++UE5+Release-5.8";

#[derive(Clone, Copy)]
struct ReviewedBuild {
    platform: &'static str,
    build: &'static str,
    program: &'static str,
    sha256: &'static str,
    commit: &'static str,
    engine: &'static str,
}

/// Reviewed standalone binaries pinned from FormaGame/forma 03-receipt.md and
/// Docs/RuntimeInventory.json at commit 08757854380862f5a2c98fd50dee0f594668a987.
/// Both implement base IPC 2 only (no diagnostics.v2.1 extension).
const REVIEWED_BUILDS: &[ReviewedBuild] = &[
    ReviewedBuild {
        platform: "windows",
        build: "shipping",
        program: "Forma-Win64-Shipping.exe",
        sha256: "047c844fcb884cd1f35851c2a892de9ef42c8b7cd1859d23111c9a822006cfad",
        commit: REVIEWED_CLIENT_COMMIT,
        engine: REVIEWED_ENGINE,
    },
    ReviewedBuild {
        platform: "windows",
        build: "development",
        program: "Forma.exe",
        sha256: "9f3e5de84bfc8f2ae089063f31ba0b5917a789d09f0d24e3c44ffa158f57450f",
        commit: REVIEWED_CLIENT_COMMIT,
        engine: REVIEWED_ENGINE,
    },
];

#[derive(clap::Args)]
pub struct Args {
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    action: Action,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Register a locally packaged Forma client using reviewed provenance or a verified receipt
    Register {
        /// Packaged installation directory, bootstrap executable, or inner executable
        path: PathBuf,
        /// Path to reviewed native build metadata (RuntimeInventory.json or schema-1 client receipt)
        #[arg(long, requires = "receipt_sha256")]
        receipt: Option<PathBuf>,
        /// Independently verified SHA-256 of the --receipt file
        #[arg(long, requires = "receipt")]
        receipt_sha256: Option<String>,
        /// Explicit registration identifier (defaults to <platform>-<build>-<sha8>)
        #[arg(long)]
        id: Option<String>,
        /// Select this client as the active default
        #[arg(long)]
        default: bool,
    },
    /// List registered clients and verify their current status
    List,
    /// Inspect detailed provenance and live verification status for a registered client
    Info {
        /// Registration identifier (defaults to the active or sole registered client)
        id: Option<String>,
    },
    /// Select the active default client when multiple installations are registered
    Use { id: String },
    /// Remove a registered client entry (including stale or moved registrations)
    Remove { id: String },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    schema: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default: Option<String>,
    clients: Vec<Build>,
}

impl Default for Inventory {
    fn default() -> Self {
        Self {
            schema: 1,
            default: None,
            clients: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
struct Build {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    executable: PathBuf,
    sha256: String,
    contract: String,
    fingerprint: String,
    role: String,
    build: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    platform: Option<String>,
    ipc: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diagnostics: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    diagnostics_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provenance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    receipt_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    engine: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    install_root: Option<PathBuf>,
}

impl Build {
    fn effective_id(&self) -> String {
        if let Some(id) = &self.id {
            return id.clone();
        }
        let short: String = self.sha256.chars().take(8).collect();
        let plat = self.platform.as_deref().unwrap_or(current_platform());
        format!("{plat}-{}-{short}", self.build)
    }

    fn effective_provenance(&self) -> &str {
        self.provenance.as_deref().unwrap_or("installer")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EngineeringReceipt {
    schema: u32,
    contract: String,
    fingerprint: String,
    role: String,
    platform: String,
    build: String,
    program: String,
    sha256: String,
    ipc: Vec<u8>,
    #[serde(default)]
    diagnostics: Option<String>,
    #[serde(default)]
    diagnostics_sha256: Option<String>,
    #[serde(default)]
    source_commit: Option<String>,
    #[serde(default)]
    engine: Option<String>,
}

#[derive(Deserialize)]
struct RuntimeInventoryDoc {
    contract: String,
    sdk: String,
    fingerprint: String,
    builds: Vec<RuntimeInventoryBuild>,
}

#[derive(Deserialize)]
struct RuntimeInventoryBuild {
    build: String,
    engine: String,
    program: String,
    sha256: String,
}

pub struct Client {
    pub id: String,
    pub exe: PathBuf,
    pub build: String,
    pub ipc: u8,
    pub extra: bool,
    pub provenance: String,
    #[cfg(windows)]
    _image: File,
}

struct ResolvedLayout {
    install_root: PathBuf,
    executable: PathBuf,
    build: String,
    program: String,
}

#[derive(Clone, Serialize)]
struct Health {
    id: String,
    status: &'static str,
    ok: bool,
    active: bool,
    build: String,
    platform: String,
    ipc: Option<u8>,
    diagnostics: &'static str,
    provenance: String,
    executable: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    install_root: Option<PathBuf>,
    expected_sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    actual_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_commit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    engine: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remediation: Option<String>,
}

fn current_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

fn digest(file: &mut File) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn open_image(exe: &Path) -> Result<File> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    Ok(options.open(exe)?)
}

fn check_native_binary(exe: &Path, allow_script: bool) -> Result<()> {
    ensure!(exe.is_file(), "expected client executable file");
    #[cfg(windows)]
    {
        let _ = allow_script;
        ensure!(
            exe.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
            "expected Windows .exe executable"
        );
        let mut header = [0u8; 2];
        File::open(exe)?
            .read_exact(&mut header)
            .context("unreadable Windows executable")?;
        ensure!(
            &header == b"MZ",
            "client file is not a valid Windows PE executable"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut header = [0u8; 4];
        File::open(exe)?
            .read_exact(&mut header)
            .context("unreadable client executable")?;
        let native = if cfg!(target_os = "macos") {
            matches!(
                u32::from_be_bytes(header),
                0xfeedfacf | 0xcffaedfe | 0xcafebabe | 0xcafebabf
            )
        } else {
            &header == b"\x7fELF"
        };
        let script = allow_script && header.starts_with(b"#!");
        ensure!(
            (native || script) && exe.metadata()?.permissions().mode() & 0o111 != 0,
            "client is not an executable binary for this platform"
        );
    }
    Ok(())
}

fn validate_manual(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "expected absolute client path");
    let exe = path
        .canonicalize()
        .context("stale client path. Reinstall or select a valid executable")?;
    check_native_binary(&exe, true)?;
    Ok(exe)
}

fn current_project_dir() -> Option<PathBuf> {
    let cwd = env::current_dir().ok()?.canonicalize().ok()?;
    if cwd.join("experience.toml").exists()
        || cwd.join("package.toml").exists()
        || cwd.join("forma.lock").exists()
    {
        Some(cwd)
    } else {
        None
    }
}

/// Reject any path inside an experience or package tree so project files can
/// never supply executables or provenance metadata.
fn inside_project_tree(path: &Path) -> bool {
    let check_dir = if path.is_dir() {
        Some(path)
    } else {
        path.parent()
    };
    if let Some(dir) = check_dir {
        for ancestor in dir.ancestors() {
            if ancestor.join("experience.toml").exists()
                || ancestor.join("package.toml").exists()
                || ancestor.join("forma.lock").exists()
            {
                return true;
            }
        }
    }
    if let Some(proj) = current_project_dir()
        && path.starts_with(&proj)
    {
        return true;
    }
    false
}

fn reject_project_tree(path: &Path, label: &str) -> Result<()> {
    if inside_project_tree(path) {
        bail!("cannot use a {label} inside a Forma experience or package directory");
    }
    Ok(())
}

fn check_safe_chain(root: &Path, rel: &[&str]) -> Result<PathBuf> {
    let mut current = root.to_path_buf();
    for segment in rel {
        current.push(segment);
        ensure!(
            sdk::store::safe(&current)?,
            "missing packaged layout component {}",
            segment
        );
    }
    Ok(current)
}

fn expected_layout_for_platform(
    platform: &str,
    build: &str,
) -> Result<(&'static [&'static str], &'static str)> {
    match (platform, build) {
        ("windows", "shipping") => {
            Ok((&["Forma", "Binaries", "Win64"], "Forma-Win64-Shipping.exe"))
        }
        ("windows", "development") => Ok((&["Forma", "Binaries", "Win64"], "Forma.exe")),
        ("macos", "shipping") => Ok((&["Forma", "Binaries", "Mac"], "Forma-Mac-Shipping")),
        ("macos", "development") => Ok((&["Forma", "Binaries", "Mac"], "Forma")),
        ("linux", "shipping") => Ok((&["Forma", "Binaries", "Linux"], "Forma-Linux-Shipping")),
        ("linux", "development") => Ok((&["Forma", "Binaries", "Linux"], "Forma")),
        _ => bail!("unsupported platform/build combination ({platform}, {build})"),
    }
}

fn matches_approved_layout(exe: &Path, platform: &str, build: &str) -> bool {
    let Some(name) = exe.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let eq = |a: &str, b: &str| {
        if platform == "windows" {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    match (platform, build) {
        ("windows", "shipping") => {
            eq(name, "Forma-Win64-Shipping.exe")
                && exe
                    .parent()
                    .is_some_and(|p| p.ends_with(Path::new("Forma/Binaries/Win64")))
        }
        ("windows", "development") => {
            eq(name, "Forma.exe")
                && exe
                    .parent()
                    .is_some_and(|p| p.ends_with(Path::new("Forma/Binaries/Win64")))
        }
        ("macos", "shipping") => {
            eq(name, "Forma-Mac-Shipping")
                && exe.parent().is_some_and(|p| {
                    p.ends_with(Path::new("Forma/Binaries/Mac"))
                        || p.ends_with(Path::new("Forma.app/Contents/MacOS"))
                })
        }
        ("macos", "development") => {
            eq(name, "Forma")
                && exe.parent().is_some_and(|p| {
                    p.ends_with(Path::new("Forma/Binaries/Mac"))
                        || p.ends_with(Path::new("Forma.app/Contents/MacOS"))
                })
        }
        ("linux", "shipping") => {
            eq(name, "Forma-Linux-Shipping")
                && exe
                    .parent()
                    .is_some_and(|p| p.ends_with(Path::new("Forma/Binaries/Linux")))
        }
        ("linux", "development") => {
            eq(name, "Forma")
                && exe
                    .parent()
                    .is_some_and(|p| p.ends_with(Path::new("Forma/Binaries/Linux")))
        }
        _ => false,
    }
}

fn find_inner_in_root(root: &Path, platform: &str) -> Result<ResolvedLayout> {
    let mut candidates: Vec<(&'static [&'static str], &'static str, &'static str)> = match platform
    {
        "windows" => vec![
            (
                &["Forma", "Binaries", "Win64"],
                "Forma-Win64-Shipping.exe",
                "shipping",
            ),
            (&["Forma", "Binaries", "Win64"], "Forma.exe", "development"),
        ],
        "macos" => vec![
            (
                &["Forma.app", "Contents", "MacOS"],
                "Forma-Mac-Shipping",
                "shipping",
            ),
            (&["Forma.app", "Contents", "MacOS"], "Forma", "development"),
            (
                &["Forma", "Binaries", "Mac"],
                "Forma-Mac-Shipping",
                "shipping",
            ),
            (&["Forma", "Binaries", "Mac"], "Forma", "development"),
        ],
        "linux" => vec![
            (
                &["Forma", "Binaries", "Linux"],
                "Forma-Linux-Shipping",
                "shipping",
            ),
            (&["Forma", "Binaries", "Linux"], "Forma", "development"),
        ],
        _ => bail!("unsupported platform {platform}"),
    };
    let mut found = Vec::new();
    for (dirs, program, build) in candidates.drain(..) {
        let mut dir_ok = true;
        let mut cur = root.to_path_buf();
        for seg in dirs {
            cur.push(seg);
            if !sdk::store::safe(&cur)? || !cur.is_dir() {
                dir_ok = false;
                break;
            }
        }
        if !dir_ok {
            continue;
        }
        let exe = cur.join(program);
        if sdk::store::safe(&exe)? && exe.is_file() {
            found.push(ResolvedLayout {
                install_root: root.to_path_buf(),
                executable: exe.canonicalize()?,
                build: build.into(),
                program: program.into(),
            });
        }
    }
    ensure!(
        !found.is_empty(),
        "no approved packaged Forma inner executable found under {}",
        root.display()
    );
    ensure!(
        found.len() == 1,
        "multiple packaged executables found under {}. Pass the specific inner executable path",
        root.display()
    );
    Ok(found.pop().unwrap())
}

fn resolve_packaged_layout_for(input: &Path, platform: &str) -> Result<ResolvedLayout> {
    let abs = if input.is_absolute() {
        input.to_path_buf()
    } else {
        env::current_dir()?.join(input)
    };
    ensure!(
        sdk::store::safe(&abs)?,
        "client path does not exist or is an unsafe symlink: {}",
        input.display()
    );
    let canonical = abs
        .canonicalize()
        .with_context(|| format!("cannot resolve client path {}", input.display()))?;

    // Directory input: packaged install root (or macOS Forma.app bundle)
    if canonical.is_dir() {
        if platform == "macos"
            && canonical.file_name().is_some_and(|n| n == "Forma.app")
            && let Some(parent) = canonical.parent()
        {
            return find_inner_in_root(parent, platform);
        }
        return find_inner_in_root(&canonical, platform);
    }

    // File input: either approved inner executable OR top-level bootstrap executable
    ensure!(
        canonical.is_file(),
        "expected packaged directory or executable file"
    );
    for build in ["shipping", "development"] {
        if matches_approved_layout(&canonical, platform, build) {
            let root = canonical
                .ancestors()
                .nth(4)
                .context("unexpected packaged binary depth")?
                .to_path_buf();
            let program = canonical
                .file_name()
                .and_then(|n| n.to_str())
                .context("non-UTF-8 executable filename")?
                .to_owned();
            // Verify every layout component inside install_root is free of symlinks/reparse points.
            let (dirs, expected_name) = expected_layout_for_platform(platform, build)?;
            if !(platform == "macos"
                && canonical
                    .parent()
                    .is_some_and(|p| p.ends_with(Path::new("Forma.app/Contents/MacOS"))))
            {
                let checked = check_safe_chain(&root, dirs)?.join(expected_name);
                ensure!(
                    sdk::store::safe(&checked)? && checked.canonicalize()? == canonical,
                    "unsafe symlink inside packaged directory layout"
                );
            } else {
                let checked =
                    check_safe_chain(&root, &["Forma.app", "Contents", "MacOS"])?.join(&program);
                ensure!(
                    sdk::store::safe(&checked)? && checked.canonicalize()? == canonical,
                    "unsafe symlink inside Forma.app bundle layout"
                );
            }
            return Ok(ResolvedLayout {
                install_root: root,
                executable: canonical,
                build: build.into(),
                program,
            });
        }
    }

    // Check bootstrap executable at package root (e.g. <root>/Forma.exe or <root>/Forma.sh)
    let is_bootstrap = match platform {
        "windows" => canonical
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Forma.exe")),
        "linux" => canonical
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "Forma.sh"),
        _ => false,
    };
    if is_bootstrap && let Some(parent) = canonical.parent() {
        return find_inner_in_root(parent, platform);
    }

    bail!(
        "path does not match an approved Unreal packaged Forma layout. Pass the packaged installation directory, bootstrap executable, or inner executable under Forma/Binaries"
    )
}

fn verify_protocol_and_diagnostics(
    ipc: &[u8],
    diagnostics: Option<&str>,
    diagnostics_sha256: Option<&str>,
) -> Result<(u8, bool)> {
    ensure!(
        !ipc.is_empty() && ipc.iter().all(|v| matches!(v, 1 | 2)),
        "unsupported client IPC protocol list"
    );
    let selected = ipc
        .iter()
        .copied()
        .max()
        .context("no shared developer protocol")?;
    let extra = diagnostics.is_some() || diagnostics_sha256.is_some();
    ensure!(
        !extra
            || (selected == 2
                && diagnostics == Some(session::PROFILE)
                && diagnostics_sha256 == Some(session::SCHEMA)),
        "incompatible diagnostic extension metadata"
    );
    Ok((selected, extra))
}

fn verify_provenance(
    layout: &ResolvedLayout,
    actual_sha256: &str,
    platform: &str,
    receipt_path: Option<&Path>,
    receipt_sha256: Option<&str>,
) -> Result<Build> {
    if let (Some(rpath), Some(expected_rhash)) = (receipt_path, receipt_sha256) {
        ensure!(
            is_hex(expected_rhash, 64),
            "expected 64-character lowercase SHA-256 for --receipt-sha256"
        );
        let abs = if rpath.is_absolute() {
            rpath.to_path_buf()
        } else {
            env::current_dir()?.join(rpath)
        };
        ensure!(
            sdk::store::safe(&abs)? && abs.is_file(),
            "receipt file missing or unsafe symlink"
        );
        let canon = abs.canonicalize()?;
        reject_project_tree(&canon, "client receipt")?;
        let bytes = crate::signing::read(&canon, MAX_RECEIPT_BYTES)
            .context("unable to read client receipt")?;
        let actual_rhash = crate::cache::digest(&bytes);
        ensure!(
            actual_rhash == expected_rhash,
            "client receipt SHA-256 mismatch (expected {expected_rhash}, got {actual_rhash})"
        );
        let doc = sdk::manifest::object(&bytes).context("invalid client receipt JSON")?;

        if doc.get("schema").is_some() {
            let rec: EngineeringReceipt = serde_json::from_value(doc)
                .context("invalid schema-1 engineering client receipt")?;
            ensure!(
                rec.schema == 1,
                "unsupported engineering client receipt schema"
            );
            ensure!(
                rec.contract == sdk::manifest::VERSION
                    && rec.fingerprint == sdk::manifest::FINGERPRINT,
                "client receipt contract or SDK fingerprint does not match Framework 1.0.0"
            );
            ensure!(
                rec.role == "standalone",
                "only standalone Forma clients may be registered (found role '{}')",
                rec.role
            );
            ensure!(
                rec.platform == platform,
                "client receipt platform '{}' does not match host platform '{platform}'",
                rec.platform
            );
            ensure!(
                matches!(rec.build.as_str(), "development" | "shipping"),
                "unsupported build type '{}' in client receipt",
                rec.build
            );
            ensure!(
                rec.build == layout.build,
                "client receipt build '{}' does not match resolved executable build '{}'",
                rec.build,
                layout.build
            );
            let name_ok = if platform == "windows" {
                rec.program.eq_ignore_ascii_case(&layout.program)
            } else {
                rec.program == layout.program
            };
            ensure!(
                name_ok,
                "client receipt program '{}' does not match resolved executable '{}'",
                rec.program,
                layout.program
            );
            ensure!(
                is_hex(&rec.sha256, 64) && rec.sha256 == actual_sha256,
                "executable SHA-256 does not match verified receipt (expected {}, got {actual_sha256})",
                rec.sha256
            );
            if let Some(commit) = &rec.source_commit {
                ensure!(
                    is_hex(commit, 40),
                    "invalid source_commit in client receipt"
                );
            }
            verify_protocol_and_diagnostics(
                &rec.ipc,
                rec.diagnostics.as_deref(),
                rec.diagnostics_sha256.as_deref(),
            )?;
            let mut ipc = rec.ipc;
            ipc.sort_unstable();
            ipc.dedup();
            return Ok(Build {
                id: None,
                executable: layout.executable.clone(),
                sha256: actual_sha256.to_owned(),
                contract: rec.contract,
                fingerprint: rec.fingerprint,
                role: rec.role,
                build: rec.build,
                platform: Some(platform.to_owned()),
                ipc,
                diagnostics: rec.diagnostics,
                diagnostics_sha256: rec.diagnostics_sha256,
                provenance: Some("engineering-receipt".into()),
                receipt_sha256: Some(actual_rhash),
                source_commit: rec.source_commit,
                engine: rec.engine,
                install_root: Some(layout.install_root.clone()),
            });
        }

        // Reviewed FormaGame/forma/Docs/RuntimeInventory.json format
        let inv: RuntimeInventoryDoc =
            serde_json::from_value(doc).context("unrecognized client receipt format")?;
        ensure!(
            inv.contract == sdk::manifest::VERSION
                && inv.sdk == sdk::manifest::COMMIT
                && inv.fingerprint == sdk::manifest::FINGERPRINT,
            "RuntimeInventory contract, SDK commit or fingerprint does not match Framework 1.0.0"
        );
        let matched = inv
            .builds
            .into_iter()
            .find(|entry| {
                let kind = entry.build.to_ascii_lowercase();
                let name_ok = if platform == "windows" {
                    entry.program.eq_ignore_ascii_case(&layout.program)
                } else {
                    entry.program == layout.program
                };
                (kind == "development" || kind == "shipping")
                    && kind == layout.build
                    && name_ok
                    && entry.sha256 == actual_sha256
            })
            .context(
                "executable SHA-256 and build type do not match any standalone build in the verified RuntimeInventory",
            )?;
        return Ok(Build {
            id: None,
            executable: layout.executable.clone(),
            sha256: actual_sha256.to_owned(),
            contract: inv.contract,
            fingerprint: inv.fingerprint,
            role: "standalone".into(),
            build: layout.build.clone(),
            platform: Some(platform.to_owned()),
            // Reviewed native RuntimeInventory builds provide base IPC 2 only.
            ipc: vec![2],
            diagnostics: None,
            diagnostics_sha256: None,
            provenance: Some("engineering-receipt".into()),
            receipt_sha256: Some(actual_rhash),
            source_commit: None,
            engine: Some(matched.engine),
            install_root: Some(layout.install_root.clone()),
        });
    }

    // Without an external receipt, match strictly against CLI-pinned reviewed builds.
    let matched = REVIEWED_BUILDS
        .iter()
        .find(|entry| {
            entry.platform == platform
                && entry.build == layout.build
                && (if platform == "windows" {
                    entry.program.eq_ignore_ascii_case(&layout.program)
                } else {
                    entry.program == layout.program
                })
                && entry.sha256 == actual_sha256
        })
        .with_context(|| {
            format!(
                "executable SHA-256 {actual_sha256} does not match a pinned reviewed Framework 1.0.0 {platform} {} client. Supply an independently verified engineering receipt with --receipt <file> --receipt-sha256 <sha256>",
                layout.build
            )
        })?;
    Ok(Build {
        id: None,
        executable: layout.executable.clone(),
        sha256: actual_sha256.to_owned(),
        contract: sdk::manifest::VERSION.into(),
        fingerprint: sdk::manifest::FINGERPRINT.into(),
        role: "standalone".into(),
        build: matched.build.into(),
        platform: Some(matched.platform.into()),
        ipc: vec![2],
        diagnostics: None,
        diagnostics_sha256: None,
        provenance: Some("reviewed-local".into()),
        receipt_sha256: None,
        source_commit: Some(matched.commit.into()),
        engine: Some(matched.engine.into()),
        install_root: Some(layout.install_root.clone()),
    })
}

fn lock_inventory(root: &Path) -> Result<File> {
    fs::create_dir_all(root).context("cannot create Forma data directory")?;
    ensure!(sdk::store::safe(root)?, "unsafe Forma data directory");
    let lock = root.join("clients.guard");
    sdk::store::safe(&lock)?;
    let guard = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock)
        .context("cannot lock client inventory")?;
    guard
        .lock()
        .context("another client registration operation is active. Retry shortly")?;
    Ok(guard)
}

fn load_inventory(path: &Path) -> Result<Inventory> {
    if !sdk::store::safe(path)? {
        return Ok(Inventory::default());
    }
    let data = crate::signing::read(path, MAX_INVENTORY_BYTES)?;
    let inv: Inventory = serde_json::from_value(sdk::manifest::object(&data)?)
        .context("invalid trusted clients.json. Back up or remove it and re-register with forma client register <path>")?;
    ensure!(
        inv.schema == 1,
        "incompatible client inventory schema in clients.json"
    );
    Ok(inv)
}

fn save_inventory(path: &Path, inv: &Inventory) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(inv)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() as u64 <= MAX_INVENTORY_BYTES,
        "client inventory too large"
    );
    sdk::store::atomic(path, &bytes)
}

fn evaluate_entry(b: &Build, active: bool, project: Option<&Path>) -> Health {
    let id = b.effective_id();
    let plat = b
        .platform
        .clone()
        .unwrap_or_else(|| current_platform().to_owned());
    let prov = b.effective_provenance().to_owned();
    let proto = verify_protocol_and_diagnostics(
        &b.ipc,
        b.diagnostics.as_deref(),
        b.diagnostics_sha256.as_deref(),
    );
    let diag_label = if proto.as_ref().is_ok_and(|(_, e)| *e) {
        session::PROFILE
    } else {
        "base"
    };
    let mut base = Health {
        id: id.clone(),
        status: "ok",
        ok: false,
        active,
        build: b.build.clone(),
        platform: plat.clone(),
        ipc: proto.as_ref().ok().map(|(v, _)| *v),
        diagnostics: diag_label,
        provenance: prov,
        executable: b.executable.clone(),
        install_root: b.install_root.clone(),
        expected_sha256: b.sha256.clone(),
        actual_sha256: None,
        source_commit: b.source_commit.clone(),
        engine: b.engine.clone(),
        receipt_sha256: b.receipt_sha256.clone(),
        detail: None,
        remediation: None,
    };

    if b.role != "standalone"
        || b.contract != sdk::manifest::VERSION
        || b.fingerprint != sdk::manifest::FINGERPRINT
        || !matches!(b.build.as_str(), "development" | "shipping")
    {
        base.status = "incompatible";
        base.detail = Some("incompatible client role, build, contract, or SDK fingerprint".into());
        base.remediation = Some(format!(
            "Remove with 'forma client remove {id}' and register a compatible Framework 1.0.0 standalone client"
        ));
        return base;
    }
    if let Some(p) = &b.platform
        && p != current_platform()
    {
        base.status = "incompatible";
        base.detail = Some(format!(
            "client platform '{p}' does not match host platform '{}'",
            current_platform()
        ));
        base.remediation = Some(format!(
            "Remove with 'forma client remove {id}' and register a client built for {}",
            current_platform()
        ));
        return base;
    }
    if let Err(err) = proto {
        base.status = "incompatible";
        base.detail = Some(err.to_string());
        base.remediation = Some(format!(
            "Remove with 'forma client remove {id}' and re-register with valid IPC metadata"
        ));
        return base;
    }
    if !b.executable.is_absolute() {
        base.status = "invalid_layout";
        base.detail = Some("registered executable path is not absolute".into());
        base.remediation = Some(format!(
            "Remove with 'forma client remove {id}' and re-register with 'forma client register <path>'"
        ));
        return base;
    }
    let safe = match sdk::store::safe(&b.executable) {
        Ok(exists) => exists,
        Err(err) => {
            base.status = "invalid_layout";
            base.detail = Some(err.to_string());
            base.remediation = Some(format!(
                "Remove with 'forma client remove {id}' and register a non-symlink packaged client"
            ));
            return base;
        }
    };
    if !safe {
        base.status = "missing";
        base.detail = Some("registered client executable is missing or moved".into());
        base.remediation = Some(format!(
            "Remove with 'forma client remove {id}' and register the new location with 'forma client register <path>'"
        ));
        return base;
    }
    let Ok(exe) = b.executable.canonicalize() else {
        base.status = "missing";
        base.detail = Some("registered client executable cannot be resolved".into());
        base.remediation = Some(format!(
            "Remove with 'forma client remove {id}' and re-register with 'forma client register <path>'"
        ));
        return base;
    };
    if inside_project_tree(&exe) || project.is_some_and(|proj| exe.starts_with(proj)) {
        base.status = "inside_experience";
        base.detail = Some("client executable resides inside this experience directory".into());
        base.remediation = Some(
            "Move the packaged client outside the experience directory and re-register it".into(),
        );
        return base;
    }
    if !matches_approved_layout(&exe, current_platform(), &b.build) {
        base.status = "invalid_layout";
        base.detail = Some("executable does not match the approved packaged Unreal layout".into());
        base.remediation = Some(format!(
            "Remove with 'forma client remove {id}' and register the inner executable under Forma/Binaries"
        ));
        return base;
    }
    if let Err(err) = check_native_binary(&exe, false) {
        base.status = "invalid_binary";
        base.detail = Some(err.to_string());
        base.remediation = Some(format!(
            "Remove with 'forma client remove {id}' and register a valid native executable"
        ));
        return base;
    }
    let actual = match open_image(&exe).and_then(|mut f| digest(&mut f)) {
        Ok(h) => h,
        Err(err) => {
            base.status = "unreadable";
            base.detail = Some(err.to_string());
            base.remediation = Some(
                "Check file permissions or re-register with 'forma client register <path>'".into(),
            );
            return base;
        }
    };
    base.actual_sha256 = Some(actual.clone());
    if actual != b.sha256 {
        base.status = "checksum_mismatch";
        base.detail = Some("client executable checksum changed since registration".into());
        base.remediation = Some(format!(
            "Re-register with 'forma client register <path>' (using updated --receipt/--receipt-sha256 if rebuilt) or remove with 'forma client remove {id}'"
        ));
        return base;
    }
    base.ok = true;
    base
}

fn matches_selection(entry: &Build, raw: &Path) -> bool {
    let Ok(entry_exe) = entry.executable.canonicalize() else {
        return false;
    };
    if let Ok(resolved) = resolve_packaged_layout_for(raw, current_platform())
        && resolved.executable == entry_exe
    {
        return true;
    }
    if let Ok(canon) = raw.canonicalize() {
        if canon == entry_exe {
            return true;
        }
        if raw
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("Forma.exe"))
            && raw.parent().is_some_and(|root| {
                entry_exe.parent() == Some(root.join("Forma/Binaries/Win64").as_path())
            })
        {
            return true;
        }
    }
    false
}

fn select_entry<'a>(inv: &'a Inventory, selected: Option<&str>) -> Result<&'a Build> {
    if let Some(sel) = selected {
        if let Some(by_id) = inv.clients.iter().find(|b| b.effective_id() == sel) {
            return Ok(by_id);
        }
        let path = Path::new(sel);
        let matches: Vec<&Build> = inv
            .clients
            .iter()
            .filter(|b| matches_selection(b, path))
            .collect();
        ensure!(
            !matches.is_empty(),
            "no matching trusted Framework 1.0.0 client for '{sel}'. Register it with 'forma client register <path>' or run 'forma client list'"
        );
        ensure!(
            matches.len() == 1,
            "ambiguous client selection '{sel}'. Choose a specific ID from 'forma client list'"
        );
        return Ok(matches[0]);
    }
    if let Some(def) = &inv.default {
        return inv
            .clients
            .iter()
            .find(|b| b.effective_id() == *def)
            .with_context(|| {
                format!(
                    "default client '{def}' is not registered. Run 'forma client list' and select one with 'forma client use <id>'"
                )
            });
    }
    ensure!(
        !inv.clients.is_empty(),
        "no trusted Framework 1.0.0 client registered. Register a packaged client with 'forma client register <path>'"
    );
    if inv.clients.len() > 1 {
        let ids = inv
            .clients
            .iter()
            .map(Build::effective_id)
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "multiple clients registered ({ids}). Select a default with 'forma client use <id>' or pass '--client <id-or-path>'"
        );
    }
    Ok(&inv.clients[0])
}

fn selected_override(path: Option<PathBuf>) -> Result<Option<String>> {
    if let Some(p) = path {
        return Ok(Some(
            p.to_str()
                .context("expected UTF-8 client identifier or path")?
                .to_owned(),
        ));
    }
    if let Some(p) = sdk::configured_client()? {
        return Ok(Some(
            p.to_str()
                .context("expected UTF-8 configured client path")?
                .to_owned(),
        ));
    }
    if let Some(v) = env::var_os("FORMA_CLIENT") {
        return Ok(Some(
            PathBuf::from(v)
                .to_str()
                .context("expected UTF-8 FORMA_CLIENT value")?
                .to_owned(),
        ));
    }
    Ok(None)
}

pub fn manual(path: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(raw) = path {
        if let Some(s) = raw.to_str()
            && let Ok(inv) = load_inventory(&sdk::location()?.join("clients.json"))
            && let Some(entry) = inv.clients.iter().find(|b| b.effective_id() == s)
        {
            let h = evaluate_entry(entry, true, None);
            ensure!(
                h.ok,
                "{}. {}",
                h.detail.unwrap_or_else(|| "client invalid".into()),
                h.remediation.unwrap_or_default()
            );
            return Ok(entry.executable.canonicalize()?);
        }
        if let Ok(layout) = resolve_packaged_layout_for(&raw, current_platform()) {
            check_native_binary(&layout.executable, false)?;
            return Ok(layout.executable);
        }
        return validate_manual(&raw);
    }
    if let Some(sel) = selected_override(None)? {
        let p = PathBuf::from(&sel);
        if p.is_absolute() && !sdk::location()?.join("clients.json").exists() {
            return validate_manual(&p);
        }
    }
    Ok(resolve(None)?.exe)
}

pub fn resolve(path: Option<PathBuf>) -> Result<Client> {
    let selected = selected_override(path)?;
    let inv = load_inventory(&sdk::location()?.join("clients.json"))?;
    let project = current_project_dir();
    resolve_from(&inv, selected.as_deref(), project.as_deref())
}

fn resolve_from(inv: &Inventory, selected: Option<&str>, project: Option<&Path>) -> Result<Client> {
    let b = select_entry(inv, selected)?;
    let id = b.effective_id();
    let (ipc, extra) = verify_protocol_and_diagnostics(
        &b.ipc,
        b.diagnostics.as_deref(),
        b.diagnostics_sha256.as_deref(),
    )?;
    ensure!(
        b.role == "standalone"
            && b.contract == sdk::manifest::VERSION
            && b.fingerprint == sdk::manifest::FINGERPRINT,
        "client '{id}' has incompatible role, contract, or SDK fingerprint. Remove with 'forma client remove {id}' and register a Framework 1.0.0 standalone build"
    );
    ensure!(
        matches!(b.build.as_str(), "development" | "shipping"),
        "client '{id}' has unsupported build type '{}'",
        b.build
    );
    if let Some(p) = &b.platform {
        ensure!(
            p == current_platform(),
            "client '{id}' targets '{p}', not '{}'",
            current_platform()
        );
    }
    ensure!(
        b.executable.is_absolute(),
        "client '{id}' path is not absolute. Re-register with 'forma client register <path>'"
    );
    ensure!(
        sdk::store::safe(&b.executable)?,
        "registered client '{id}' is missing or moved. Remove with 'forma client remove {id}' and register the new location with 'forma client register <path>'"
    );
    let exe = b.executable.canonicalize().with_context(|| {
        format!(
            "registered client '{id}' cannot be resolved. Remove with 'forma client remove {id}' and re-register"
        )
    })?;
    ensure!(
        !inside_project_tree(&exe) && !project.is_some_and(|p| exe.starts_with(p)),
        "cannot launch client '{id}' from inside an experience directory"
    );
    ensure!(
        matches_approved_layout(&exe, current_platform(), &b.build),
        "client '{id}' does not match the approved packaged Unreal executable layout. Re-register with 'forma client register <path>'"
    );
    check_native_binary(&exe, false)?;
    let mut image = open_image(&exe)?;
    let actual = digest(&mut image)?;
    ensure!(
        actual == b.sha256,
        "client '{id}' executable checksum changed since registration. Verify the new build, then run 'forma client register <path> --receipt <file> --receipt-sha256 <trusted-digest>' or remove with 'forma client remove {id}'"
    );
    Ok(Client {
        id,
        exe,
        build: b.build.clone(),
        ipc,
        extra,
        provenance: b.effective_provenance().to_owned(),
        #[cfg(windows)]
        _image: image,
    })
}

pub struct Diagnosis {
    pub summary: Result<String>,
    pub stale_warning: Option<String>,
}

pub fn diagnosis(json: bool) -> Diagnosis {
    let summary = resolve(None).map(|c| {
        format!(
            "standalone client '{}' verified ({} · IPC {} · {} · {}) · {} · {}",
            c.id,
            c.build,
            c.ipc,
            if c.extra { session::PROFILE } else { "base" },
            c.provenance,
            if json {
                "verified executable".into()
            } else {
                c.exe.display().to_string()
            },
            if cfg!(windows) {
                "native readiness requires forma dev"
            } else {
                "manual launch only on this platform"
            }
        )
    });
    let stale_warning = (|| -> Option<String> {
        let inv = load_inventory(&sdk::location().ok()?.join("clients.json")).ok()?;
        if inv.clients.len() <= 1 {
            return None;
        }
        let project = current_project_dir();
        let active_id = select_entry(&inv, selected_override(None).ok().flatten().as_deref())
            .ok()
            .map(Build::effective_id);
        let stale: Vec<String> = inv
            .clients
            .iter()
            .filter(|b| Some(b.effective_id()) != active_id)
            .map(|b| evaluate_entry(b, false, project.as_deref()))
            .filter(|h| !h.ok)
            .map(|h| format!("{} ({})", h.id, h.status))
            .collect();
        if stale.is_empty() {
            None
        } else {
            Some(format!(
                "Unhealthy secondary client registrations: {}. Clean up with 'forma client remove <id>'",
                stale.join(", ")
            ))
        }
    })();
    Diagnosis {
        summary,
        stale_warning,
    }
}

fn generate_id(inv: &Inventory, platform: &str, build: &str, sha256: &str) -> String {
    let base = format!("{platform}-{build}-{}", &sha256[..8]);
    if !inv.clients.iter().any(|b| b.effective_id() == base) {
        return base;
    }
    for n in 2..=999 {
        let candidate = format!("{base}-{n}");
        if !inv.clients.iter().any(|b| b.effective_id() == candidate) {
            return candidate;
        }
    }
    format!("{platform}-{build}-{}", &sha256[..16])
}

pub fn run(args: Args) -> Result<()> {
    let mut emitted_json = false;
    let result = execute(args.action, args.json, &mut emitted_json);
    if args.json && result.is_err() && !emitted_json {
        println!(
            "{}",
            json!({"schema":1,"ok":false,"error":"Client operation failed. Retry without --json for details"})
        );
    }
    result
}

fn execute(action: Action, json_out: bool, emitted_json: &mut bool) -> Result<()> {
    let root = sdk::location()?;
    let path = root.join("clients.json");
    match action {
        Action::Register {
            path: input,
            receipt,
            receipt_sha256,
            id,
            default,
        } => {
            let platform = current_platform();
            let layout = resolve_packaged_layout_for(&input, platform)?;
            reject_project_tree(&layout.executable, "client executable")?;
            reject_project_tree(&layout.install_root, "packaged client directory")?;
            check_native_binary(&layout.executable, false)?;
            let mut image = open_image(&layout.executable)?;
            let actual_sha = digest(&mut image)?;
            drop(image);

            let mut entry = verify_provenance(
                &layout,
                &actual_sha,
                platform,
                receipt.as_deref(),
                receipt_sha256.as_deref(),
            )?;

            let _guard = lock_inventory(&root)?;
            let mut inv = load_inventory(&path)?;

            let existing_by_path = inv.clients.iter().position(|b| {
                b.executable
                    .canonicalize()
                    .ok()
                    .is_some_and(|p| p == layout.executable)
                    || b.executable == layout.executable
            });

            let assigned_id = if let Some(explicit) = id {
                ensure!(
                    valid_id(&explicit),
                    "invalid client id '{explicit}'. Use 1-64 lowercase letters, digits, '.', '_' or '-'"
                );
                if let Some(pos) = inv
                    .clients
                    .iter()
                    .position(|b| b.effective_id() == explicit)
                    && Some(pos) != existing_by_path
                {
                    let prior = &inv.clients[pos];
                    let still_there = sdk::store::safe(&prior.executable).unwrap_or(false);
                    ensure!(
                        !still_there,
                        "client id '{explicit}' is already registered for another live installation. Remove it with 'forma client remove {explicit}' first or choose another --id"
                    );
                    // Stale moved entry with the same explicit ID: replace it cleanly.
                    inv.clients.remove(pos);
                }
                explicit
            } else if let Some(pos) = existing_by_path {
                inv.clients[pos].effective_id()
            } else {
                generate_id(&inv, platform, &entry.build, &entry.sha256)
            };

            entry.id = Some(assigned_id.clone());
            // Re-locate by path or ID after any stale removal above.
            if let Some(pos) = inv.clients.iter().position(|b| {
                b.effective_id() == assigned_id
                    || b.executable
                        .canonicalize()
                        .ok()
                        .is_some_and(|p| p == layout.executable)
                    || b.executable == layout.executable
            }) {
                inv.clients[pos] = entry.clone();
            } else {
                inv.clients.push(entry.clone());
            }

            if default || inv.clients.len() == 1 {
                inv.default = Some(assigned_id.clone());
            }
            save_inventory(&path, &inv)?;

            let active = inv.default.as_deref() == Some(assigned_id.as_str());
            let health = evaluate_entry(&entry, active, None);
            if json_out {
                *emitted_json = true;
                println!(
                    "{}",
                    json!({
                        "schema": 1,
                        "ok": true,
                        "client": health,
                        "default": inv.default,
                    })
                );
            } else {
                println!(
                    "Registered client '{}' ({} · {} · IPC {} · {} · {})",
                    health.id,
                    health.platform,
                    health.build,
                    health.ipc.unwrap_or(2),
                    health.diagnostics,
                    health.provenance
                );
                println!("Executable: {}", health.executable.display());
                println!("SHA-256:    {}", health.expected_sha256);
                if active {
                    println!("Active default client.");
                } else {
                    println!("Select as default with: forma client use {}", health.id);
                }
            }
            Ok(())
        }
        Action::List => {
            let inv = load_inventory(&path)?;
            let project = current_project_dir();
            let active_id = select_entry(&inv, selected_override(None)?.as_deref())
                .ok()
                .map(Build::effective_id);
            let rows: Vec<Health> = inv
                .clients
                .iter()
                .map(|b| {
                    let active = active_id.as_deref() == Some(b.effective_id().as_str());
                    evaluate_entry(b, active, project.as_deref())
                })
                .collect();
            if json_out {
                *emitted_json = true;
                println!(
                    "{}",
                    json!({
                        "schema": 1,
                        "ok": true,
                        "default": inv.default,
                        "clients": rows,
                    })
                );
            } else if rows.is_empty() {
                println!(
                    "No clients registered. Register a packaged client with 'forma client register <path>'"
                );
            } else {
                for r in &rows {
                    let mark = if r.active { "*" } else { " " };
                    println!(
                        "{mark} {} [{}] {} {} IPC {} ({}) {} {}",
                        r.id,
                        r.status,
                        r.platform,
                        r.build,
                        r.ipc.map(|v| v.to_string()).unwrap_or_else(|| "?".into()),
                        r.diagnostics,
                        r.provenance,
                        r.executable.display()
                    );
                    if let Some(rem) = &r.remediation {
                        println!("    remediation: {rem}");
                    }
                }
            }
            Ok(())
        }
        Action::Info { id } => {
            let inv = load_inventory(&path)?;
            let project = current_project_dir();
            let selection = selected_override(None)?;
            let reason = if sdk::configured_client()?.is_some() {
                "saved client override"
            } else if selection.is_some() {
                "FORMA_CLIENT"
            } else if inv.default.is_some() {
                "registered default"
            } else {
                "sole registration"
            };
            let selected = select_entry(&inv, selection.as_deref());
            let target = if let Some(explicit) = id {
                inv.clients
                    .iter()
                    .find(|b| b.effective_id() == explicit)
                    .with_context(|| {
                        format!("client '{explicit}' is not registered. Run 'forma client list'")
                    })?
            } else {
                *selected.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?
            };
            let active = selected.is_ok_and(|b| b.effective_id() == target.effective_id());
            let reason = if active { reason } else { "not selected" };
            let h = evaluate_entry(target, active, project.as_deref());
            if json_out {
                *emitted_json = true;
                println!(
                    "{}",
                    json!({
                        "schema": 1,
                        "ok": h.ok,
                        "client": h,
                        "selection":reason,
                        "default": inv.default,
                    })
                );
            } else {
                println!("ID:          {}", h.id);
                println!("Selection:   {reason}");
                println!("Status:      {}", h.status);
                println!("Active:      {}", if h.active { "yes" } else { "no" });
                println!("Platform:    {}", h.platform);
                println!("Build:       {}", h.build);
                println!(
                    "IPC:         {} ({})",
                    h.ipc
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "invalid".into()),
                    h.diagnostics
                );
                println!("Provenance:  {}", h.provenance);
                println!("Executable:  {}", h.executable.display());
                if let Some(root_dir) = &h.install_root {
                    println!("Install:     {}", root_dir.display());
                }
                println!("SHA-256:     {}", h.expected_sha256);
                if let Some(actual) = &h.actual_sha256
                    && actual != &h.expected_sha256
                {
                    println!("Actual hash: {actual}");
                }
                if let Some(commit) = &h.source_commit {
                    println!("Commit:      {commit}");
                }
                if let Some(engine) = &h.engine {
                    println!("Engine:      {engine}");
                }
                if let Some(rhash) = &h.receipt_sha256 {
                    println!("Receipt:     {rhash}");
                }
                if let Some(detail) = &h.detail {
                    println!("Detail:      {detail}");
                }
                if let Some(rem) = &h.remediation {
                    println!("Remediation: {rem}");
                }
            }
            ensure!(
                h.ok,
                "registered client '{}' is not healthy ({})",
                h.id,
                h.status
            );
            Ok(())
        }
        Action::Use { id } => {
            let _guard = lock_inventory(&root)?;
            let mut inv = load_inventory(&path)?;
            let entry = inv
                .clients
                .iter()
                .find(|b| b.effective_id() == id)
                .with_context(|| {
                    format!("client '{id}' is not registered. Run 'forma client list'")
                })?
                .clone();
            let mut h = evaluate_entry(&entry, true, None);
            ensure!(
                h.ok,
                "cannot select unhealthy client '{id}' ({}). {}",
                h.status,
                h.remediation.unwrap_or_default()
            );
            inv.default = Some(id.clone());
            save_inventory(&path, &inv)?;
            sdk::clear_client()?;
            h.active = select_entry(&inv, selected_override(None)?.as_deref())
                .is_ok_and(|b| b.effective_id() == id);
            if env::var_os("FORMA_CLIENT").is_some() && !json_out {
                eprintln!("FORMA_CLIENT overrides the registered default until unset.");
            }
            if json_out {
                *emitted_json = true;
                println!(
                    "{}",
                    json!({"schema":1,"ok":true,"default":inv.default,"client":h})
                );
            } else {
                println!("Selected default client '{id}'");
            }
            Ok(())
        }
        Action::Remove { id } => {
            let _guard = lock_inventory(&root)?;
            let mut inv = load_inventory(&path)?;
            let pos = inv
                .clients
                .iter()
                .position(|b| b.effective_id() == id)
                .with_context(|| {
                    format!("client '{id}' is not registered. Run 'forma client list'")
                })?;
            let removed = inv.clients.remove(pos);
            if inv.default.as_deref() == Some(id.as_str()) {
                inv.default = if inv.clients.len() == 1 {
                    Some(inv.clients[0].effective_id())
                } else {
                    None
                };
            }
            save_inventory(&path, &inv)?;
            if let Ok(Some(cfg_client)) = sdk::configured_client()
                && (cfg_client == removed.executable || cfg_client.to_str() == Some(id.as_str()))
            {
                let _ = sdk::clear_client();
            }
            if json_out {
                *emitted_json = true;
                println!(
                    "{}",
                    json!({"schema":1,"ok":true,"removed":id,"default":inv.default})
                );
            } else {
                println!("Removed client registration '{id}'");
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_binary_path(root: &Path, build: &str) -> PathBuf {
        let (dirs, name) = expected_layout_for_platform(current_platform(), build).unwrap();
        let mut p = root.to_path_buf();
        for seg in dirs {
            p.push(seg);
        }
        p.push(name);
        p
    }

    #[test]
    fn require_unique_reviewed_standalone_binary() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let install_root = tmp.path().join("Game ë");
        let path = test_binary_path(&install_root, "development");
        fs::create_dir_all(path.parent().unwrap())?;
        fs::copy(env::current_exe()?, &path)?;
        let exe = path.canonicalize()?;
        let hash = digest(&mut File::open(&exe)?)?;
        let build = || Build {
            id: Some("dev-client".into()),
            executable: exe.clone(),
            sha256: hash.clone(),
            contract: "1.0.0".into(),
            fingerprint: sdk::manifest::FINGERPRINT.into(),
            role: "standalone".into(),
            build: "development".into(),
            platform: Some(current_platform().into()),
            ipc: vec![2],
            diagnostics: None,
            diagnostics_sha256: None,
            provenance: Some("engineering-receipt".into()),
            receipt_sha256: None,
            source_commit: None,
            engine: None,
            install_root: Some(install_root.clone()),
        };
        let project = tmp.path().join("game");
        let resolve_entries = |entries: Vec<Build>| {
            let inv = Inventory {
                schema: 1,
                default: None,
                clients: entries,
            };
            resolve_from(&inv, None, Some(&project))
        };
        assert!(resolve_entries(vec![]).is_err());
        assert!(resolve_entries(vec![build(), build()]).is_err());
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
            Build {
                platform: Some("unsupported-os".into()),
                ..build()
            },
        ] {
            assert!(resolve_entries(vec![bad]).is_err());
        }
        let inv = Inventory {
            schema: 1,
            default: None,
            clients: vec![build()],
        };
        // Selecting by packaged install directory works
        assert_eq!(
            resolve_from(&inv, Some(install_root.to_str().unwrap()), Some(&project))?.ipc,
            2
        );
        // Selecting by ID works
        assert_eq!(
            resolve_from(&inv, Some("dev-client"), Some(&project))?.ipc,
            2
        );
        // Client inside project is rejected
        assert!(resolve_from(&inv, None, exe.parent()).is_err());
        Ok(())
    }

    #[test]
    fn resolves_windows_packaged_layouts_for_dir_bootstrap_and_inner() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("ShippingWin64");
        let inner = root.join("Forma/Binaries/Win64/Forma-Win64-Shipping.exe");
        fs::create_dir_all(inner.parent().unwrap())?;
        fs::write(&inner, b"MZfake")?;
        let boot = root.join("Forma.exe");
        fs::write(&boot, b"bootstrap")?;

        let from_dir = resolve_packaged_layout_for(&root, "windows")?;
        let from_boot = resolve_packaged_layout_for(&boot, "windows")?;
        let from_inner = resolve_packaged_layout_for(&inner, "windows")?;
        assert_eq!(from_dir.executable, inner.canonicalize()?);
        assert_eq!(from_boot.executable, from_dir.executable);
        assert_eq!(from_inner.executable, from_dir.executable);
        assert_eq!(from_dir.build, "shipping");
        assert_eq!(from_dir.program, "Forma-Win64-Shipping.exe");

        // Adding Development exe alongside Shipping makes directory/bootstrap ambiguous
        let dev = root.join("Forma/Binaries/Win64/Forma.exe");
        fs::write(&dev, b"MZdev")?;
        assert!(resolve_packaged_layout_for(&root, "windows").is_err());
        assert!(resolve_packaged_layout_for(&boot, "windows").is_err());
        assert_eq!(
            resolve_packaged_layout_for(&dev, "windows")?.build,
            "development"
        );
        Ok(())
    }

    #[test]
    fn reviewed_windows_builds_match_base_ipc2_without_diagnostics() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Packaged");
        let inner = root.join("Forma/Binaries/Win64/Forma-Win64-Shipping.exe");
        fs::create_dir_all(inner.parent().unwrap())?;
        fs::write(&inner, b"MZ")?;
        let layout = resolve_packaged_layout_for(&root, "windows")?;
        // Unreviewed checksum without receipt must fail
        assert!(verify_provenance(&layout, &"1".repeat(64), "windows", None, None).is_err());
        // Exact reviewed 03-receipt Shipping checksum succeeds with base IPC 2 and no diagnostics
        let built = verify_provenance(
            &layout,
            "047c844fcb884cd1f35851c2a892de9ef42c8b7cd1859d23111c9a822006cfad",
            "windows",
            None,
            None,
        )?;
        assert_eq!(built.ipc, vec![2]);
        assert!(built.diagnostics.is_none());
        assert!(built.diagnostics_sha256.is_none());
        assert_eq!(built.provenance.as_deref(), Some("reviewed-local"));
        assert_eq!(built.source_commit.as_deref(), Some(REVIEWED_CLIENT_COMMIT));
        Ok(())
    }

    #[test]
    fn runtime_inventory_receipt_verifies_and_rejects_editor_dll() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("Packaged");
        let inner = root.join("Forma/Binaries/Win64/Forma.exe");
        fs::create_dir_all(inner.parent().unwrap())?;
        fs::write(&inner, b"MZ")?;
        let layout = resolve_packaged_layout_for(&root, "windows")?;

        let inv_json = json!({
            "contract": "1.0.0",
            "sdk": sdk::manifest::COMMIT,
            "fingerprint": sdk::manifest::FINGERPRINT,
            "builds": [
                {
                    "build": "Development",
                    "engine": REVIEWED_ENGINE,
                    "program": "Forma.exe",
                    "sha256": "a".repeat(64),
                    "from": "cases"
                },
                {
                    "build": "Development Editor",
                    "engine": REVIEWED_ENGINE,
                    "program": "UnrealEditor-Forma.dll",
                    "sha256": "b".repeat(64),
                    "from": "cases"
                }
            ]
        });
        let receipt_path = tmp.path().join("RuntimeInventory.json");
        let bytes = serde_json::to_vec_pretty(&inv_json)?;
        fs::write(&receipt_path, &bytes)?;
        let rhash = crate::cache::digest(&bytes);

        // Wrong receipt digest fails
        assert!(
            verify_provenance(
                &layout,
                &"a".repeat(64),
                "windows",
                Some(&receipt_path),
                Some(&"0".repeat(64))
            )
            .is_err()
        );
        // Correct receipt digest + matching standalone Development binary succeeds (base IPC 2)
        let built = verify_provenance(
            &layout,
            &"a".repeat(64),
            "windows",
            Some(&receipt_path),
            Some(&rhash),
        )?;
        assert_eq!(built.build, "development");
        assert_eq!(built.ipc, vec![2]);
        assert!(built.diagnostics.is_none());
        assert_eq!(built.receipt_sha256.as_deref(), Some(rhash.as_str()));

        // Receipt inside an experience directory is rejected
        let exp = tmp.path().join("my-exp");
        fs::create_dir_all(&exp)?;
        fs::write(exp.join("experience.toml"), "schema = 1\n")?;
        let bad_receipt = exp.join("RuntimeInventory.json");
        fs::write(&bad_receipt, &bytes)?;
        assert!(
            verify_provenance(
                &layout,
                &"a".repeat(64),
                "windows",
                Some(&bad_receipt),
                Some(&rhash)
            )
            .is_err()
        );
        Ok(())
    }
}
