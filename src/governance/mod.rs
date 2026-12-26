//! Local registry review simulator. Actor IDs stand in for authenticated service events.
mod policy;
mod snapshot;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use snapshot::Files;
use std::{
    fs,
    io::Write,
    num::NonZeroU64 as Id,
    path::{Path, PathBuf},
};

#[derive(clap::Args)]
pub struct ContextArgs {
    /// Existing local governance sandbox
    #[arg(long)]
    sandbox: PathBuf,
    /// Simulated GitHub account ID
    #[arg(long)]
    actor: Id,
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Validate and review local registry changes without live credentials
    Governance {
        #[arg(long, global = true)]
        sandbox: Option<PathBuf>,
        #[command(subcommand)]
        action: Action,
    },
    /// Request withdrawal of one version in a local sandbox
    Yank {
        package: String,
        #[command(flatten)]
        context: ContextArgs,
    },
    /// Request reinstatement of one version in a local sandbox
    Unyank {
        package: String,
        #[command(flatten)]
        context: ContextArgs,
    },
    /// Request package deprecation in a local sandbox
    Deprecate {
        id: String,
        #[arg(long)]
        replacement: Option<String>,
        #[command(flatten)]
        context: ContextArgs,
    },
}

#[derive(clap::Subcommand)]
pub enum Action {
    /// Import a trusted registry snapshot into a new directory
    Init {
        snapshot: PathBuf,
        #[arg(long, required = true)]
        reviewer: Vec<Id>,
        /// Local artifact directory or loopback HTTP fixture root
        #[arg(long)]
        artifacts: Option<String>,
        #[arg(long)]
        maintainer_yanks: bool,
    },
    /// Check a complete candidate snapshot without queuing it
    Validate {
        candidate: PathBuf,
        #[arg(long)]
        actor: Id,
    },
    /// Validate and queue a complete candidate snapshot
    Submit {
        candidate: PathBuf,
        #[arg(long)]
        actor: Id,
    },
    /// Show review history
    List,
    /// Inspect a review including exact before and after contents
    Show { number: usize },
    /// Record the recipient's consent to an invitation or transfer
    Accept {
        number: usize,
        #[arg(long)]
        actor: Id,
    },
    /// Repeat validation and apply one reviewed change to the sandbox
    Approve {
        number: usize,
        #[arg(long)]
        actor: Id,
    },
    /// Close a proposal without applying it
    Reject {
        number: usize,
        #[arg(long)]
        actor: Id,
        #[arg(long)]
        reason: String,
    },
    /// Write the accepted snapshot to a new directory
    Export { destination: PathBuf },
}

#[derive(clap::ValueEnum, Clone, Serialize, Deserialize)]
pub enum Role {
    Maintainer,
    Contributor,
}

#[derive(Serialize, Deserialize)]
pub(crate) enum Change {
    Submission {
        path: String,
        text: String,
    },
    Withdrawal {
        package: String,
        yank: bool,
    },
    Deprecate {
        id: String,
        replacement: Option<String>,
    },
    Invite {
        namespace: String,
        account: Id,
        role: Role,
    },
    Remove {
        namespace: String,
        account: Id,
    },
    Transfer {
        namespace: String,
        account: Id,
    },
}
impl Change {
    fn recipient(&self) -> Option<Id> {
        match self {
            Self::Invite { account, .. } | Self::Transfer { account, .. } => Some(*account),
            _ => None,
        }
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Patch {
    path: String,
    before: Option<String>,
    after: String,
    description: String,
}
#[derive(Serialize, Deserialize)]
enum Decision {
    Approved(Id),
    Rejected { reviewer: Id, reason: String },
}
#[derive(Serialize, Deserialize)]
struct Review {
    author: Id,
    change: Change,
    patch: Patch,
    consent: Option<Id>,
    decision: Option<Decision>,
}
impl Review {
    fn summary(&self, n: usize) {
        let status = match &self.decision {
            Some(Decision::Approved(_)) => "Approved",
            Some(Decision::Rejected { .. }) => "Rejected",
            None if self.consent != self.change.recipient() => "Awaiting consent",
            None => "Pending review",
        };
        println!(
            "#{n}  {status}  {}  author github:{}",
            self.patch.description, self.author
        );
    }
    fn reviewer(&self, id: Id, allowed: &[Id]) -> Result<()> {
        ensure!(
            allowed.contains(&id)
                && id != self.author
                && Some(id) != self.change.recipient()
                && !matches!(self.change,Change::Remove{account,..} if account==id),
            "independent authorized reviewer required"
        );
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct State {
    schema: u32,
    reviewers: Vec<Id>,
    artifacts: Option<String>,
    maintainer_yanks: bool,
    files: Files,
    reviews: Vec<Review>,
}
const STATE: &str = "governance-v1.json";
const LIMIT: usize = 64 * 1024 * 1024;

impl State {
    fn save(&self, root: &Path) -> Result<()> {
        let data = serde_json::to_vec(self)?;
        ensure!(
            data.len() <= LIMIT,
            "governance sandbox size limit exceeded"
        );
        let mut file = tempfile::NamedTempFile::new_in(root)?;
        file.write_all(&data)?;
        file.as_file().sync_all()?;
        file.persist(root.join(STATE))?;
        Ok(())
    }
    fn queue(&mut self, change: Change, actor: Id, offline: bool) -> Result<()> {
        let patch = self.check(&change, actor, offline)?;
        ensure!(
            !self
                .reviews
                .iter()
                .any(|r| r.decision.is_none() && r.patch == patch),
            "duplicate pending proposal"
        );
        self.reviews.push(Review {
            author: actor,
            change,
            patch,
            consent: None,
            decision: None,
        });
        Ok(())
    }
    fn index(&self, n: usize) -> Result<usize> {
        ensure!(n > 0 && n <= self.reviews.len(), "unknown review");
        Ok(n - 1)
    }
    fn decide(&mut self, n: usize, id: Id, rejection: Option<String>, offline: bool) -> Result<()> {
        let i = self.index(n)?;
        let r = &self.reviews[i];
        ensure!(r.decision.is_none(), "review already closed");
        r.reviewer(id, &self.reviewers)?;
        if let Some(reason) = rejection {
            ensure!(
                !reason.trim().is_empty()
                    && reason.len() <= 2048
                    && !reason.chars().any(char::is_control),
                "invalid rejection reason"
            );
            self.reviews[i].decision = Some(Decision::Rejected {
                reviewer: id,
                reason,
            });
        } else {
            ensure!(
                r.consent == r.change.recipient(),
                "recipient consent required"
            );
            ensure!(
                self.files.get(&r.patch.path) == r.patch.before.as_ref(),
                "stale proposal: target changed"
            );
            let checked = self.check(&r.change, r.author, offline)?;
            ensure!(checked == r.patch, "reviewed contents changed");
            self.files.insert(checked.path, checked.after);
            snapshot::indexes(&mut self.files)?;
            self.reviews[i].decision = Some(Decision::Approved(id));
        }
        Ok(())
    }
}

fn access(root: &Path, f: impl FnOnce(&mut State) -> Result<Option<usize>>) -> Result<()> {
    ensure!(
        root.symlink_metadata()?.is_dir(),
        "expected a sandbox directory"
    );
    let guard = root.join("review.lock");
    ensure!(guard.symlink_metadata()?.is_file(), "invalid sandbox lock");
    let lock = fs::File::options().read(true).write(true).open(guard)?;
    lock.try_lock()
        .context("another review operation is active")?;
    let mut state: State = serde_json::from_str(&snapshot::read(&root.join(STATE), LIMIT)?)?;
    ensure!(state.schema == 1, "unsupported governance schema");
    if let Some(n) = f(&mut state)? {
        state.save(root)?;
        state.reviews[n - 1].summary(n);
    }
    Ok(())
}

impl ContextArgs {
    pub(crate) fn propose(self, change: Change, registry: Option<String>) -> Result<()> {
        ensure!(registry.is_none(), "governance uses local sandboxes only");
        access(&self.sandbox, |state| {
            state.queue(change, self.actor, true)?;
            Ok(Some(state.reviews.len()))
        })
    }
}

impl Command {
    pub fn run(self, registry: Option<String>, offline: bool) -> Result<()> {
        ensure!(registry.is_none(), "governance uses local sandboxes only");
        let (root, action) = match self {
            Self::Yank { package, context } => {
                return context.propose(
                    Change::Withdrawal {
                        package,
                        yank: true,
                    },
                    None,
                );
            }
            Self::Unyank { package, context } => {
                return context.propose(
                    Change::Withdrawal {
                        package,
                        yank: false,
                    },
                    None,
                );
            }
            Self::Deprecate {
                id,
                replacement,
                context,
            } => return context.propose(Change::Deprecate { id, replacement }, None),
            Self::Governance { sandbox, action } => {
                (sandbox.context("specify --sandbox DIRECTORY")?, action)
            }
        };
        if let Action::Init {
            snapshot,
            reviewer,
            artifacts,
            maintainer_yanks,
        } = action
        {
            let files = snapshot::load(&snapshot)?;
            snapshot::validate_base(&files)?;
            let artifacts = artifacts.map(policy::fixture_root).transpose()?;
            let state = State {
                schema: 1,
                reviewers: reviewer,
                artifacts,
                maintainer_yanks,
                files,
                reviews: vec![],
            };
            fs::create_dir(&root).context("use a new sandbox directory")?;
            fs::File::create_new(root.join("review.lock"))?;
            state.save(&root)?;
            println!("Created local governance sandbox {}", root.display());
            return Ok(());
        }
        access(&root, |state| {
            match action {
                Action::Init { .. } => unreachable!(),
                Action::Validate { candidate, actor } => {
                    let change = snapshot::diff(&state.files, &candidate)?;
                    let patch = state.check(&change, actor, offline)?;
                    println!(
                        "Validation passed. Manual review required for {}",
                        patch.description
                    );
                }
                Action::Submit { candidate, actor } => {
                    let change = snapshot::diff(&state.files, &candidate)?;
                    state.queue(change, actor, offline)?;
                    return Ok(Some(state.reviews.len()));
                }
                Action::Show { number } => {
                    let review = &state.reviews[state.index(number)?];
                    review.summary(number);
                    println!("File {}", review.patch.path);
                    println!(
                        "Consent {:?}  Decision {}",
                        review.consent,
                        serde_json::to_string(&review.decision)?
                    );
                    for (label, contents) in [
                        ("Before", review.patch.before.as_deref()),
                        ("After", Some(review.patch.after.as_str())),
                    ] {
                        println!("--- {label} ---");
                        if let Some(text) = contents {
                            for line in text.split('\n') {
                                let rendered: String = line
                                    .chars()
                                    .map(|c| match c {
                                        '"' | '\'' => c.to_string(),
                                        _ => c.escape_debug().to_string(),
                                    })
                                    .collect();
                                println!("| {rendered}");
                            }
                        } else {
                            println!("(new file)");
                        }
                    }
                }
                Action::List => {
                    for (i, r) in state.reviews.iter().enumerate() {
                        r.summary(i + 1);
                    }
                }
                Action::Export { destination } => snapshot::export(&state.files, &destination)?,
                Action::Accept { number, actor } => {
                    let i = state.index(number)?;
                    let r = &mut state.reviews[i];
                    ensure!(
                        r.decision.is_none()
                            && r.consent.is_none()
                            && r.change.recipient() == Some(actor),
                        "only the intended recipient may accept a pending invitation or transfer"
                    );
                    r.consent = Some(actor);
                    return Ok(Some(number));
                }
                Action::Approve { number, actor } => {
                    state.decide(number, actor, None, offline)?;
                    return Ok(Some(number));
                }
                Action::Reject {
                    number,
                    actor,
                    reason,
                } => {
                    state.decide(number, actor, Some(reason), offline)?;
                    return Ok(Some(number));
                }
            }
            Ok(None)
        })
    }
}
