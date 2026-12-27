use super::{client, sdk};
use crate::{
    archive::Project,
    local::{development, experience_file},
};
use anyhow::{Result, ensure};
use serde::Serialize;
use std::{
    env,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};

fn compiler() -> Option<PathBuf> {
    let cwd = env::current_dir().ok()?.canonicalize().ok()?;
    // Restrict automatic discovery to absolute PATH entries outside the project.
    let mut paths = Vec::new();
    if let Some(path) = env::var_os("FORMA_LUAC") {
        paths.push(PathBuf::from(path))
    } else {
        for dir in env::split_paths(&env::var_os("PATH")?) {
            for name in ["luac5.4", "luac54", "luac"] {
                paths.push(dir.join(format!("{name}{}", env::consts::EXE_SUFFIX)));
            }
        }
    }
    paths
        .into_iter()
        .filter(|p| p.is_absolute() && p.is_file())
        .filter_map(|p| p.canonicalize().ok())
        .find(|p| {
            !p.starts_with(&cwd)
                && Command::new(p).arg("-v").output().is_ok_and(|o| {
                    o.status.success()
                        && [o.stdout, o.stderr]
                            .iter()
                            .any(|s| s.starts_with(b"Lua 5.4."))
                })
        })
}

pub(super) struct Tools {
    compiler: Option<PathBuf>,
    sdk: Option<sdk::Sdk>,
}
impl Tools {
    pub fn has_compiler(&self) -> bool {
        self.compiler.is_some()
    }
    pub fn discover() -> Self {
        Self {
            compiler: compiler(),
            sdk: sdk::current().ok().flatten(),
        }
    }
    pub fn validate(&self, p: &Project) -> Result<Vec<String>> {
        let mut warnings = vec![];
        for (name, bytes) in p.entries().filter(|(n, _)| n.ends_with(".lua")) {
            ensure!(
                !bytes.starts_with(b"\x1bLua"),
                "expected Lua source in {name}"
            );
            if let Some(tool) = &self.compiler {
                let mut child = Command::new(tool)
                    .args(["-p", "-"])
                    .stdin(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()?;
                let sent = child.stdin.take().unwrap().write_all(bytes);
                let status = child.wait()?;
                ensure!(
                    status.success(),
                    "Lua syntax error in {name}. Run luac -p on that file for details"
                );
                sent?;
            }
            if let Some(sdk) = &self.sdk {
                for line in String::from_utf8_lossy(bytes).lines() {
                    let Some(call) = line
                        .trim()
                        .strip_prefix("Forma.")
                        .and_then(|s| s.split_once('('))
                        .map(|v| v.0)
                    else {
                        continue;
                    };
                    if !call
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_')
                    {
                        continue;
                    }
                    if let Some((ns, method)) = call.split_once('.')
                        && !sdk.api["namespaces"][ns]
                            .as_array()
                            .is_some_and(|fs| fs.iter().any(|f| f["name"] == method))
                    {
                        warnings.push(format!("{name}: unknown Forma.{call} in selected SDK"));
                    }
                }
            }
        }
        Ok(warnings)
    }
}

// Machine-readable logs can end up in CI. Never forward arbitrary values
// from a manifest, filesystem path or parser diagnostic to them.
fn public_failure(message: &str) -> &'static str {
    const CATEGORIES: &[&str] = &[
        "Lua syntax error",
        "expected Lua source",
        "missing or excluded script",
        "duplicate script",
        "invalid package.toml",
        "expected package.toml",
        "could not read package.toml (maximum 256 KiB)",
        "expected regular experience manifest up to 2 MiB",
        "expected regular lockfile up to 16 MiB",
        "invalid experience manifest",
        "missing package.toml or experience manifest",
        "invalid forma.lock",
        "missing forma.lock",
        "forma.lock roots differ from experience",
        "resources exist without forma.lock",
        "unmanaged entry in resources",
        "interrupted transaction",
        "missing or modified",
        "source changed",
        "changed local source",
        "missing local source",
        "invalid source",
        "dependency mismatch",
        "private artifact origin or role mismatch",
        "private role mismatch",
        "mixed private and public bindings",
    ];
    CATEGORIES
        .iter()
        .copied()
        .find(|prefix| message.starts_with(prefix))
        .unwrap_or("Invalid project input. Run without --json for local details")
}

#[derive(Serialize)]
struct Finding {
    check: &'static str,
    status: &'static str,
    message: String,
}
pub fn report(json: bool, doctor: bool) -> Result<ExitCode> {
    let mut rows = vec![];
    let mut add = |check, status, message: String| {
        rows.push(Finding {
            check,
            status,
            message,
        })
    };
    add(
        "platform",
        "pass",
        format!(
            "forma {} · {} {}",
            env!("CARGO_PKG_VERSION"),
            env::consts::OS,
            env::consts::ARCH
        ),
    );
    let tools = Tools::discover();
    match &tools.sdk {
        Some(s) => add(
            "sdk",
            if s.compatible() { "pass" } else { "warning" },
            format!("SDK {} with LuaLS declarations", s.version),
        ),
        None => add(
            "sdk",
            "warning",
            "SDK missing or invalid. Run forma sdk install --path <SDK>".into(),
        ),
    }
    if tools.compiler.is_some() {
        add("lua", "pass", "Lua 5.4 compiler available".into())
    } else {
        add(
            "lua",
            "warning",
            "Lua syntax skipped. Set FORMA_LUAC to an absolute Lua 5.4 compiler path".into(),
        )
    }
    if env::var_os("FORMA_CLIENT").is_none() {
        add(
            "client",
            "not_applicable",
            "No development client configured".into(),
        )
    } else if client(None).is_ok() {
        add("client", "pass", "Configured executable found".into())
    } else {
        add("client", "warning", "Invalid FORMA_CLIENT".into())
    }
    let mut checked_lua = false;
    let mut validate = |project: &Project| -> Result<Vec<String>> {
        checked_lua |= project.names().any(|name| name.ends_with(".lua"));
        let warnings = tools.validate(project)?;
        if json && !warnings.is_empty() {
            return Ok(vec![format!(
                "{} unknown Forma API references",
                warnings.len()
            )]);
        }
        Ok(warnings)
    };
    let result = (|| -> Result<()> {
        let package = Path::new("package.toml").try_exists()?;
        let exp = experience_file()?;
        ensure!(
            !(package && exp.is_some()),
            "ambiguous package and experience"
        );
        if package {
            let project = Project::load(Path::new("."))?;
            add("package", "pass", project.manifest().package.id.clone());
            add("installation", "not_applicable", "Package source".into());
            if project.manifest().package.kind == "resource"
                && let Some(sdk) = &tools.sdk
                && let Ok(config) = crate::signing::read(Path::new(".luarc.json"), 256 * 1024)
                && String::from_utf8_lossy(&config).contains(".forma/forma.lua")
            {
                if sdk.linked() {
                    add(
                        "annotations",
                        "pass",
                        "Project declarations match the selected SDK".into(),
                    );
                } else {
                    add(
                        "annotations",
                        "warning",
                        "Project declarations missing or stale. Run forma sdk link".into(),
                    );
                }
            }
            if !doctor {
                for msg in validate(&project)? {
                    add("api", "warning", msg)
                }
            }
        } else if let Some(file) = exp {
            let count = development::inspect(|project| {
                if !doctor {
                    for msg in validate(project)? {
                        add("api", "warning", msg)
                    }
                }
                Ok(())
            })?;
            add("experience", "pass", file.into());
            match count {
                None => add("installation", "not_applicable", "Empty experience".into()),
                Some(n) => add(
                    "installation",
                    "pass",
                    format!("Lock and installed resources verified ({n} packages)"),
                ),
            }
        } else if doctor {
            add("project", "not_applicable", "Outside a project".into())
        } else {
            anyhow::bail!("missing package.toml or experience manifest")
        }
        Ok(())
    })();
    if result.is_ok() && checked_lua && tools.has_compiler() {
        add(
            "syntax",
            "pass",
            "Selected Lua sources checked with Lua 5.4".into(),
        );
    }
    if let Err(err) = result {
        let msg = if json {
            public_failure(&err.to_string()).to_owned()
        } else {
            format!("{err:#}")
        };
        add("validation", "failed", msg);
    }
    let ok = rows.iter().all(|r| r.status != "failed");
    if json {
        println!("{}", serde_json::json!({"schema":1,"ok":ok,"checks":rows}));
    } else {
        for r in rows {
            println!("[{}] {}: {}", r.status, r.check, r.message)
        }
    }
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
