use super::*;
use std::{fs::TryLockError, thread};

/// Stable categories for local failures. Native denials retain their Rejection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Failure {
    Busy,
    Timeout,
    Cancelled,
    InstanceReplaced,
    InvalidProfile,
    Startup,
    Shutdown,
    Unavailable,
    InvalidResponse,
}
impl Failure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Timeout => "timeout",
            Self::Cancelled => "cancelled",
            Self::InstanceReplaced => "instance_replaced",
            Self::InvalidProfile => "invalid_profile",
            Self::Startup => "startup_failed",
            Self::Shutdown => "shutdown_failed",
            Self::Unavailable => "unavailable",
            Self::InvalidResponse => "invalid_response",
        }
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}
impl std::error::Error for Failure {}

#[derive(Clone, Copy)]
pub(super) struct Budget<'a> {
    pub end: Instant,
    pub cancel: &'a dyn Fn() -> bool,
}
impl Budget<'_> {
    pub fn check(self) -> Result<()> {
        if (self.cancel)() {
            bail!(Failure::Cancelled)
        }
        if Instant::now() >= self.end {
            bail!(Failure::Timeout)
        }
        Ok(())
    }
    pub fn pause(self, delay: Duration) -> Result<()> {
        self.check()?;
        thread::sleep(delay.min(self.end.saturating_duration_since(Instant::now())));
        self.check()
    }
}

pub(super) fn attempt(path: &Path) -> Result<Option<File>> {
    match guard(path) {
        Ok(f) => Ok(Some(f)),
        Err(e)
            if matches!(
                e.downcast_ref::<TryLockError>(),
                Some(TryLockError::WouldBlock)
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

/// FIFO admission across CLI processes. A ticket is live only while its OS
/// lock is held. The next arrival reaps abandoned slots under the admission
/// lock. A nonparticipating SDK client still sees the normal control.guard.
pub(super) fn control_lock(root: &Path, budget: Budget<'_>) -> Result<File> {
    budget.check()?;
    let queue = root.join(".control-wait");
    dir(&queue)?;
    queued_lock(root, &queue, budget)
}

fn queued_lock(root: &Path, queue: &Path, budget: Budget<'_>) -> Result<File> {
    let cutoff = budget.end.min(Instant::now() + Duration::from_secs(10));
    let mut delay = Duration::from_millis(5);
    let mut wait = || -> Result<()> {
        budget.check()?;
        if Instant::now() >= cutoff {
            return Err(anyhow::Error::new(Failure::Busy)
                .context("control.guard remained busy. Retry the command"));
        }
        budget.pause(delay.min(cutoff.saturating_duration_since(Instant::now())))?;
        delay = (delay * 2).min(Duration::from_millis(50));
        Ok(())
    };
    let gate = loop {
        if let Some(f) = attempt(&queue.join("admit"))? {
            break f;
        }
        wait()?;
    };
    let mut prior = Vec::new();
    for entry in fs::read_dir(queue)? {
        let entry = entry?;
        if entry.file_name() == "admit" {
            continue;
        }
        let n = entry
            .file_name()
            .to_string_lossy()
            .parse::<u64>()
            .context("invalid control ticket")?;
        ensure!(
            entry.file_name() == n.to_string().as_str(),
            "noncanonical control ticket"
        );
        let path = entry.path();
        regular(&path)?;
        if let Some(old) = attempt(&path)? {
            drop(old);
            fs::remove_file(path)?;
        } else {
            prior.push(n)
        }
    }
    prior.sort_unstable();
    let number = prior
        .last()
        .copied()
        .unwrap_or(0)
        .checked_add(1)
        .context("control queue overflow")?;
    let ticket = File::create_new(queue.join(number.to_string()))?;
    ticket.try_lock()?;
    drop(gate);
    // Wait for earlier admissions only. While our ticket exists no earlier
    // number can be reused. Avoid recreating slots reaped by another waiter.
    for n in prior.into_iter().rev() {
        let path = queue.join(n.to_string());
        loop {
            budget.check()?;
            let file = match File::options().read(true).write(true).open(&path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(e.into()),
            };
            match file.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => wait()?,
                Err(e) => return Err(e.into()),
            }
        }
    }
    loop {
        budget.check()?;
        if let Some(lock) = attempt(&root.join("control.guard"))? {
            budget.check()?;
            return Ok(lock);
        }
        wait()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    };
    fn later() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }
    // Windows exercises the public profile API in the standard-user pipe harness.
    #[cfg(unix)]
    #[test]
    fn caller_deadline_cancel_and_queue_recovery() -> Result<()> {
        let root = tempfile::tempdir()?;
        let m = Manager::at(root.path().join("store"))?;
        let p = m.create(root.path(), "waiter", 7777)?;
        let runtime = p.path().join("runtime");
        let blocker = guard(&runtime.join("control.guard"))?;
        let start = Instant::now();
        let error = m
            .request_until(&p, Operation::Status, later(), &|| {
                start.elapsed() >= Duration::from_millis(30)
            })
            .unwrap_err();
        assert_eq!(error.downcast_ref::<Failure>(), Some(&Failure::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(2));
        let error = m
            .request_until(
                &p,
                Operation::Status,
                Instant::now() + Duration::from_millis(40),
                &|| false,
            )
            .unwrap_err();
        assert_eq!(error.downcast_ref::<Failure>(), Some(&Failure::Timeout));
        drop(blocker);
        assert_eq!(m.request(&p, Operation::Status)?["supervisor"], "inactive");
        assert_eq!(
            m.request(&p, Operation::Health)
                .unwrap_err()
                .downcast_ref::<Failure>(),
            Some(&Failure::Unavailable)
        );
        assert_eq!(
            m.profile(Some("missing"))
                .err()
                .unwrap()
                .downcast_ref::<Failure>(),
            Some(&Failure::InvalidProfile)
        );
        Ok(())
    }
    #[test]
    fn parallel_transactions_are_exclusive_and_make_progress() -> Result<()> {
        let root = tempfile::tempdir()?;
        let queue = tempfile::tempdir()?;
        let inside = AtomicUsize::new(0);
        let barrier = Arc::new(Barrier::new(5));
        thread::scope(|scope| -> Result<()> {
            let mut jobs = vec![];
            for _ in 0..5 {
                let (root, queue, inside, barrier) =
                    (root.path(), queue.path(), &inside, barrier.clone());
                jobs.push(scope.spawn(move || -> Result<()> {
                    barrier.wait();
                    for _ in 0..20 {
                        let _guard = queued_lock(
                            root,
                            queue,
                            Budget {
                                end: later(),
                                cancel: &|| false,
                            },
                        )?;
                        assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0);
                        thread::sleep(Duration::from_millis(1));
                        assert_eq!(inside.fetch_sub(1, Ordering::SeqCst), 1);
                    }
                    Ok(())
                }));
            }
            for j in jobs {
                j.join().unwrap()?;
            }
            Ok(())
        })
    }
}
