//! Publication is resumable by reconciling verified remote state on each attempt.
pub(crate) mod plan;
mod remote;
#[cfg(test)]
mod tests;

use super::{AuthenticationProvider, github::Github};
use crate::{package_id, registry};
use anyhow::{Context, Result, bail, ensure};
use plan::Plan;
use remote::{Review, Session, branch};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
};

#[derive(clap::Args, Default)]
pub struct Args {
    #[command(subcommand)]
    command: Option<Action>,
    /// Package directory, or discover from the current directory
    path: Option<PathBuf>,
    /// Validate and preview without making remote changes
    #[arg(long)]
    dry_run: bool,
    /// Recover matching uploads and registry submissions
    #[arg(long)]
    resume: bool,
    /// Prefix the release tag with the package ID
    #[arg(long)]
    monorepo: bool,
    /// Confirm public release and registry submission
    #[arg(long, short)]
    yes: bool,
    /// Require CI credentials and never prompt
    #[arg(long, global = true)]
    non_interactive: bool,
    /// Emit machine-readable output
    #[arg(long, global = true)]
    json: bool,
}
#[derive(clap::Subcommand)]
enum Action {
    /// Check approval or submission state for ID@version
    Status { package: String },
}

fn root(path: Option<&Path>) -> Result<PathBuf> {
    if let Some(dir) = path {
        return Ok(dir.to_owned());
    }
    std::env::current_dir()?
        .ancestors()
        .find(|dir| dir.join("package.toml").is_file())
        .map(Path::to_owned)
        .context("no package.toml found in current directory or ancestors")
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Progress {
    checksum: String,
    tag: String,
    account: String,
    stage: String,
    release_id: Option<u64>,
}
impl Progress {
    fn read(path: &Path) -> Result<Option<Self>> {
        if !path.try_exists()? {
            return Ok(None);
        }
        ensure!(
            path.symlink_metadata()?.is_file() && path.metadata()?.len() < 4096,
            "unsafe recovery file"
        );
        let state: Self = toml::from_str(&fs::read_to_string(path)?)
            .map_err(|_| anyhow::anyhow!("invalid publication recovery data"))?;
        ensure!(
            matches!(
                state.stage.as_str(),
                "Built"
                    | "Release created"
                    | "Uploaded"
                    | "Pending review"
                    | "Rejected"
                    | "Merged, awaiting registry confirmation"
            ),
            "invalid publication stage"
        );
        Ok(Some(state))
    }
    fn save(&mut self, path: &Path, stage: &str) -> Result<()> {
        self.stage = stage.into();
        let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        file.write_all(toml::to_string(self)?.as_bytes())?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        Ok(())
    }
}

fn review_result(mut result: Value, review: Review) -> Value {
    result["status"] = json!(review.state);
    result["submission"] = json!(format!(
        "https://github.com/FormaGame/registry/pull/{}",
        review.number
    ));
    result
}
fn status(api: &Session<'_>, spec: &str, dir: Option<&Path>) -> Result<Value> {
    let (id, version) = spec.split_once('@').context("use package.id@version")?;
    package_id(id)?;
    semver::Version::parse(version)?;
    let mut result = json!({"package":id,"version":version,"registry":"official"});
    let snapshot = api.snapshot(id)?;
    if let Some((state, hash)) = snapshot.accepted(version)? {
        result["status"] = json!(state);
        result["sha256"] = json!(hash);
        return Ok(result);
    }
    let name = branch(id, version);
    if let Some(pr) = api.review(&name)? {
        return Ok(review_result(result, pr));
    }
    result["status"] = json!("Not submitted");
    if let Some(dir) = dir
        && !dir.join(".forma").is_symlink()
        && let Some(saved) = Progress::read(&dir.join(".forma").join(format!("{name}.toml")))?
        && saved.account == api.user.account_id
    {
        result["last_local_stage"] = json!(saved.stage);
        result["sha256"] = json!(saved.checksum);
    }
    Ok(result)
}

fn confirm(args: &Args, summary: &Value) -> Result<()> {
    if args.yes {
        return Ok(());
    }
    ensure!(
        !args.non_interactive && !args.json && io::stdin().is_terminal(),
        "use --yes to confirm public uploads and registry submission"
    );
    eprintln!("{}", serde_json::to_string_pretty(summary)?);
    eprint!("Create public release assets and submit the registry change? [y/N] ");
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    ensure!(
        matches!(answer.trim().to_ascii_lowercase().as_str(), "yes" | "y"),
        "publication cancelled"
    );
    Ok(())
}

fn publish(api: &Session<'_>, args: &Args, dir: &Path, plan: &Plan) -> Result<Value> {
    let p = &plan.manifest.package;
    let branch = branch(&p.id, &p.version);
    let folder = dir.join(".forma");
    ensure!(!folder.is_symlink(), "unsafe publication directory");
    let file = folder.join(format!("{branch}.toml"));
    let mut progress = Progress {
        checksum: plan.assets[0].hash.clone(),
        tag: plan.tag.clone(),
        account: api.user.account_id.clone(),
        stage: "Built".into(),
        release_id: None,
    };
    let previous = Progress::read(&file)?;
    if let Some(saved) = &previous {
        ensure!(
            saved.checksum == progress.checksum
                && saved.tag == progress.tag
                && saved.account == progress.account,
            "different build, tag or publisher for existing publication"
        );
    }
    let snapshot = api.snapshot(&p.id)?;
    let role = api.authorize(&snapshot, plan)?;
    if let Some((state, hash)) = snapshot.accepted(&p.version)? {
        if args.resume && hash == progress.checksum {
            let mut result = plan.summary();
            result["status"] = json!(state);
            return Ok(result);
        }
        bail!(
            "{}@{} already registered. Published versions are immutable. Increment package.version",
            p.id,
            p.version
        );
    }
    let target = api.destinations(&snapshot, plan)?;
    let mut report = plan.summary();
    report["publisher"] = json!(api.user.label());
    report["role"] = json!(role);
    report["target_commit"] = json!(target);
    let existing = api.review(&branch)?;
    if let Some(review) = existing {
        ensure!(
            args.resume || args.dry_run,
            "existing registry submission. Use publish status or --resume"
        );
        if review.state == "Pending review" {
            api.check_pending(
                plan,
                &branch,
                &snapshot,
                previous.as_ref().and_then(|s| s.release_id),
            )?;
        }
        return Ok(review_result(report, review));
    }
    let release = api.release(plan)?;
    if let Some(id) = previous.as_ref().and_then(|s| s.release_id) {
        ensure!(
            release.as_ref().is_some_and(|r| r["id"] == id),
            "previous GitHub release missing or replaced"
        );
    }
    let time = release
        .as_ref()
        .and_then(|r| r["published_at"].as_str())
        .unwrap_or("2000-01-01T00:00:00Z");
    // Round-trip the proposed schema before any writes. The final timestamp
    // always comes from the actual release, never from this preflight.
    plan.metadata(snapshot.record.as_deref(), &api.user.account_id, time)?;
    if let Some(r) = &release {
        let found = api.assets(plan, r, false)?;
        report["existing_assets"] = json!(found);
        ensure!(
            args.dry_run || previous.is_some() || found > 0,
            "unrelated release has no matching assets or local recovery record"
        );
        ensure!(
            args.resume || args.dry_run,
            "release already exists. Inspect it and use --resume to reuse matching assets"
        );
    }
    if args.dry_run {
        report["status"] = json!("Dry run");
        return Ok(report);
    }
    confirm(args, &report)?;
    if !folder.try_exists()? {
        fs::create_dir(&folder)?;
    }
    ensure!(
        folder.symlink_metadata()?.is_dir(),
        "unsafe publication directory"
    );
    let guard_path = folder.join(format!("{branch}.guard"));
    ensure!(!guard_path.is_symlink(), "unsafe guard path");
    let guard = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(guard_path)?;
    guard.try_lock().context("another publication is active")?;
    ensure!(
        Progress::read(&file)? == previous,
        "publication changed during preflight. Retry with --resume"
    );
    if previous.is_none() {
        progress.save(&file, "Built")?;
    }
    let release = match release {
        Some(value) => value,
        None => api.create_release(plan, &target)?,
    };
    progress.release_id = Some(release["id"].as_u64().context("missing release ID")?);
    progress.save(&file, "Release created")?;
    let time = release["published_at"]
        .as_str()
        .context("missing release timestamp")?;
    api.assets(plan, &release, true)?;
    progress.save(&file, "Uploaded")?;
    let current = api.snapshot(&p.id)?;
    api.authorize(&current, plan)?;
    ensure!(
        snapshot.repo_id == current.repo_id && current.accepted(&p.version)?.is_none(),
        "registry changed or another submission claimed this version"
    );
    let text = plan.metadata(current.record.as_deref(), &api.user.account_id, time)?;
    let review = api.submit(&current, plan, &branch, &text)?;
    progress.save(&file, review.state)?;
    Ok(review_result(report, review))
}

fn execute(args: &Args, raw: Option<String>, offline: bool) -> Result<Value> {
    let scope = registry::selected(raw)?;
    ensure!(
        scope == registry::OFFICIAL,
        "publication supports only the official registry"
    );
    let plan = if args.command.is_none() {
        let dir = root(args.path.as_deref())?;
        let plan = Plan::build(&dir, args.monorepo)?;
        if offline && args.dry_run {
            let mut summary = plan.summary();
            summary["status"] = json!("Local validation only");
            summary["remote_checks"] = json!(false);
            return Ok(summary);
        }
        Some((dir, plan))
    } else {
        None
    };
    ensure!(
        !offline,
        "use --dry-run --offline for local validation only"
    );
    if let Some(Action::Status { package }) = &args.command {
        let (id, version) = package.split_once('@').context("use package.id@version")?;
        package_id(id)?;
        semver::Version::parse(version)?;
    }
    let github = Github::new();
    let token = super::credential(&scope, args.non_interactive)?;
    let user = github.account(&token)?;
    let api = Session {
        github: &github,
        token: &token,
        user: &user,
        #[cfg(test)]
        cache: None,
    };
    match &args.command {
        Some(Action::Status { package }) => {
            status(&api, package, root(args.path.as_deref()).ok().as_deref())
        }
        None => {
            let (dir, plan) = plan.unwrap();
            publish(&api, args, &dir, &plan)
        }
    }
}

pub fn run(args: Args, raw: Option<String>, offline: bool) -> Result<std::process::ExitCode> {
    let result = execute(&args, raw, offline);
    if args.json {
        match result {
            Ok(output) => println!("{output}"),
            Err(e) => {
                println!("{}", json!({"error":format!("{e:#}")}));
                return Ok(std::process::ExitCode::FAILURE);
            }
        }
    } else {
        let result = result?;
        for (key, v) in result.as_object().unwrap() {
            if let Some(s) = v.as_str() {
                println!("{key}: {s}");
            } else {
                println!("{key}: {v}");
            }
        }
    }
    Ok(std::process::ExitCode::SUCCESS)
}
