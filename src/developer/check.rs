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
    let paths = [PathBuf::from(env::var_os("FORMA_LUAC")?)];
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
            } else {
                // Parse as text only. Never call the compiled function.
                mlua::Lua::new_with(mlua::StdLib::NONE, mlua::LuaOptions::default())
                    .map_err(|_| anyhow::anyhow!("Lua parser unavailable"))?
                    .load(bytes)
                    .set_mode(mlua::ChunkMode::Text)
                    .set_name(name)
                    .into_function()
                    .map_err(|e| {
                        let msg = e.to_string();
                        let line = msg
                            .split(':')
                            .find_map(|x| x.parse::<usize>().ok())
                            .unwrap_or_default();
                        anyhow::anyhow!("Lua syntax error in {name}:{line}")
                    })?;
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
        "unknown Framework capability",
        "project runtime",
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
    match sdk::default_version() {
        Ok(default) => add(
            "default",
            "pass",
            default.unwrap_or_else(|| "No default SDK".into()),
        ),
        Err(e) => add(
            "storage",
            "failed",
            if json {
                "Cannot access SDK data. Check permissions and sdks.json".into()
            } else {
                format!("Check Forma data permissions and sdks.json. {e}")
            },
        ),
    }
    if let Some(s) = &tools.sdk {
        add(
            "sdk",
            if s.compatible() { "pass" } else { "warning" },
            format!(
                "SDK {} · API contract {} · {}",
                s.version,
                s.contract(),
                s.source()
            ),
        );
        if Path::new("package.toml").exists() || experience_file().ok().flatten().is_some() {
            if s.linked() {
                add(
                    "annotations",
                    "pass",
                    "Project declarations match the selected SDK".into(),
                );
            } else {
                add(
                    "annotations",
                    "warning",
                    "Editor declarations missing or stale. Run forma sdk repair".into(),
                );
            }
        }
    } else if sdk::current().is_err() {
        add(
            "sdk",
            "failed",
            "SDK integrity or selection failed. Framework requires 1.0.0. Migrate older projects in a copy or run forma sdk repair"
                .into(),
        );
    } else {
        match sdk::unselected() {
            Ok((state, note)) => add(
                "sdk",
                "warning",
                format!("No SDK selected ({state}). {note}"),
            ),
            Err(_) => add(
                "sdk",
                "failed",
                "SDK damaged or incompatible. Restore the verified 1.0.0 kit.".into(),
            ),
        }
    }
    add(
        "lua",
        "pass",
        if tools.compiler.is_some() {
            "External Lua 5.4 compiler available"
        } else {
            "Built-in Lua 5.4 syntax checker"
        }
        .into(),
    );
    add(
        "framework",
        "pass",
        format!(
            "SDK target {} · source {} · fingerprint {}",
            sdk::manifest::VERSION,
            sdk::manifest::COMMIT,
            sdk::manifest::FINGERPRINT
        ),
    );
    if doctor {
        match crate::server::storage(Path::new(".")) {
            Ok(n) => add(
                "storage",
                if n < sdk::manifest::ARCHIVE_SIZE * 2 {
                    "warning"
                } else {
                    "pass"
                },
                format!("{n} bytes available on the project volume"),
            ),
            Err(_) => add(
                "storage",
                "warning",
                "Cannot measure free space on the project volume".into(),
            ),
        }
        add("development","info","Standalone only. Enable Developer Mode, authorize the exact project and disconnect remote sessions. If the game opens without the project, check client info, IPC support and the registered build fingerprint.".into());
    }
    let client_diag = client::diagnosis(json);
    match client_diag.summary {
        Ok(note) => add("client", "pass", note),
        Err(e) => add(
            "client",
            "warning",
            format!("Developer session blocked. {e}"),
        ),
    }
    if let Some(warning) = client_diag.stale_warning {
        add("client_inventory", "warning", warning);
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
            if let Some(sdk) = &tools.sdk {
                sdk.check_runtime(&project)?;
            }
            if !doctor {
                for msg in validate(&project)? {
                    add("api", "warning", msg)
                }
            }
        } else if let Some(file) = exp {
            let count = development::inspect(|project| {
                if let Some(sdk) = &tools.sdk {
                    sdk.check_runtime(project)?;
                }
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
    if result.is_ok() && checked_lua {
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
