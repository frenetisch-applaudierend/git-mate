//! Land a resolution on its branch, or throw it away.

use std::path::{Path, PathBuf};

use crate::output::CommandError;

use super::state::{Paths, State, Status};

/// What `resolve accept` did.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Accepted {
    pub branch: String,
    pub old_tip: String,
    pub new_tip: String,
    /// The checked-out worktree's uncommitted changes could not be reapplied
    /// and were left in the stash.
    pub stash_kept: bool,
    /// Branches stacked on the branch, which updates skipped while the
    /// resolution was pending.
    pub skipped_children: Vec<String>,
    /// Where the shell went, having been in the removed hidden worktree.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cd: Option<PathBuf>,
}

/// What `resolve reject` did.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rejected {
    pub branch: String,
    /// The agent was still running without git-mate, and was stopped.
    pub stopped_agent: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cd: Option<PathBuf>,
}

pub fn load(branch: &str) -> Result<State, CommandError> {
    super::state::load(branch)?.ok_or_else(|| {
        CommandError::branch(
            format!("{branch} has no resolution to review"),
            "no_pending_resolution",
            branch,
        )
    })
}

pub fn accept(branch: &str) -> Result<Accepted, CommandError> {
    let state = load(branch)?;
    let status = state.status();
    if status.agent_alive() {
        return Err(running(branch, status));
    }
    let review = super::checks::review(&state)?;
    let new_tip = match (&review.head, review.failures.is_empty()) {
        (Some(head), true) => head.clone(),
        _ => {
            let reasons: Vec<&str> = review.failures.iter().map(|f| f.message.as_str()).collect();
            return Err(CommandError::with_data(
                format!(
                    "the resolution of {branch} can't be accepted: {}; fix it in {} or reject it",
                    reasons.join("; "),
                    crate::output::display_path(&state.paths()?.worktree)
                ),
                "resolution_failed",
                serde_json::json!({ "branch": branch, "failures": review.failures }),
            ));
        }
    };

    let branch_ref = format!("refs/heads/{branch}");
    let current = crate::git::resolve_ref(&branch_ref)?;
    if current != state.old_tip {
        return Err(branch_moved(branch, &state.old_tip, &current, false));
    }

    let paths = state.paths()?;
    let worktrees = crate::git::list_worktrees()?;
    // Also the worktree the branch is being rebased in: finishing or
    // aborting that rebase would overwrite what is accepted here.
    let checked_out = crate::git::worktree_of_branch(branch, &worktrees).map(|wt| wt.path.clone());
    if let Some(path) = &checked_out
        && let Some(operation) = crate::git::operation_in_progress(super::workspace::utf8(path)?)
    {
        return Err(CommandError::with_data(
            format!(
                "a {operation} is in progress in {}; finish or abort it, then accept",
                crate::output::display_path(path)
            ),
            "operation_in_progress",
            serde_json::json!({ "path": path, "operation": operation, "retryWith": [] }),
        ));
    }
    let cd = leave_hidden_worktree(&paths, checked_out.as_deref(), &worktrees)?;

    let mut stashed = false;
    if let Some(path) = &checked_out {
        let path = super::workspace::utf8(path)?;
        if !crate::git::is_worktree_clean(path)? {
            crate::git::stash_push_in(path, &format!("git-mate resolve accept {branch}"))?;
            stashed = true;
        }
    }
    let reflog = format!(
        "git-mate resolve: accept resolution onto {}",
        state.base.branch
    );
    if let Err(e) = crate::git::update_ref_from(&branch_ref, &new_tip, &state.old_tip, &reflog) {
        let mut stash_kept = false;
        if let (true, Some(path)) = (stashed, &checked_out) {
            stash_kept =
                crate::git::stash_pop_in(super::workspace::utf8(path)?, "stash@{0}").is_err();
        }
        let current = crate::git::resolve_ref(&branch_ref).unwrap_or(e);
        return Err(branch_moved(branch, &state.old_tip, &current, stash_kept));
    }

    let mut stash_kept = false;
    if let Some(path) = &checked_out {
        let path = super::workspace::utf8(path)?;
        crate::git::reset_hard_in(path, &new_tip)?;
        if stashed {
            stash_kept = crate::git::stash_pop_in(path, "stash@{0}").is_err();
        }
    }
    super::workspace::remove(&paths)?;
    if let Some(dir) = &cd {
        crate::shell_protocol::emit_cd(dir);
    }

    Ok(Accepted {
        branch: branch.to_string(),
        old_tip: state.old_tip.clone(),
        new_tip,
        stash_kept,
        skipped_children: stacked_on(branch, &state.old_tip)?,
        cd,
    })
}

pub fn reject(branch: &str) -> Result<Rejected, CommandError> {
    let state = load(branch)?;
    let status = state.status();
    if status == Status::Running {
        return Err(running(branch, status));
    }
    let stopped_agent = status == Status::Orphaned;
    if stopped_agent {
        stop_agent(&state)?;
    }
    let paths = state.paths()?;
    let worktrees = crate::git::list_worktrees()?;
    let checked_out = crate::git::worktree_for_branch(branch, &worktrees).map(|wt| wt.path.clone());
    let cd = leave_hidden_worktree(&paths, checked_out.as_deref(), &worktrees)?;
    super::workspace::remove(&paths)?;
    if let Some(dir) = &cd {
        crate::shell_protocol::emit_cd(dir);
    }
    Ok(Rejected {
        branch: branch.to_string(),
        stopped_agent,
        cd,
    })
}

fn running(branch: &str, status: Status) -> CommandError {
    let message = match status {
        Status::Orphaned => format!(
            "the agent resolving {branch} is still running without git-mate; reject the resolution to stop it"
        ),
        _ => format!("the agent is still resolving {branch}; wait for it to finish"),
    };
    CommandError::with_data(
        message,
        "resolution_running",
        serde_json::json!({ "branch": branch, "status": status }),
    )
}

fn branch_moved(branch: &str, expected: &str, actual: &str, stash_kept: bool) -> CommandError {
    let mut message = format!(
        "{branch} moved since its resolution started (expected {}, found {}); nothing was changed",
        short(expected),
        short(actual)
    );
    if stash_kept {
        message = format!(
            "{branch} moved since its resolution started; its worktree's uncommitted changes could not be reapplied and were left in the stash"
        );
    }
    CommandError::with_data(
        message,
        "branch_moved",
        serde_json::json!({
            "branch": branch,
            "expected": expected,
            "actual": actual,
            "stashKept": stash_kept,
        }),
    )
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(12)]
}

/// If the current directory is inside the hidden worktree about to be
/// removed, move to the branch's worktree, else the main worktree, so that
/// what follows (and the shell) doesn't run in a deleted directory.
fn leave_hidden_worktree(
    paths: &Paths,
    checked_out: Option<&Path>,
    worktrees: &[crate::git::WorktreeEntry],
) -> Result<Option<PathBuf>, String> {
    let Ok(cwd) = std::env::current_dir() else {
        return Ok(None);
    };
    let hidden = std::fs::canonicalize(&paths.worktree).unwrap_or_else(|_| paths.worktree.clone());
    let cwd = std::fs::canonicalize(&cwd).unwrap_or(cwd);
    if !cwd.starts_with(&hidden) {
        return Ok(None);
    }
    let target = match checked_out {
        Some(path) => path.to_path_buf(),
        None => worktrees
            .first()
            .map(|wt| wt.path.clone())
            .ok_or("no worktrees found")?,
    };
    std::env::set_current_dir(&target)
        .map_err(|e| format!("could not enter {}: {e}", target.display()))?;
    Ok(Some(std::fs::canonicalize(&target).unwrap_or(target)))
}

/// Local branches other than `branch` that contain `tip`: stacked on it.
fn stacked_on(branch: &str, tip: &str) -> Result<Vec<String>, String> {
    let mut children = Vec::new();
    for (other, _) in crate::git::list_local_branches_with_upstream()? {
        if other == branch {
            continue;
        }
        let other_tip = crate::git::resolve_ref(&format!("refs/heads/{other}"))?;
        if other_tip != tip && crate::git::is_ancestor(tip, &other_tip)? {
            children.push(other);
        }
    }
    Ok(children)
}

/// Stop an orphaned agent: SIGTERM, a grace period, then SIGKILL.
fn stop_agent(state: &State) -> Result<(), String> {
    let (Some(pid), Some(started)) = (state.agent_pid, state.agent_started_at.as_deref()) else {
        return Ok(());
    };
    let alive = || super::state::process_started_at(pid).as_deref() == Some(started);
    let signal = |sig: &str| {
        // Its children first (e.g. what `sh -c` runs for a custom agent):
        // once it is gone, they can't be found by their parent any more.
        crate::llm::signal_children(pid, sig.trim_start_matches('-'));
        let _ = std::process::Command::new("kill")
            .args([sig, &pid.to_string()])
            .status();
    };
    signal("-TERM");
    for _ in 0..50 {
        if !alive() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    signal("-KILL");
    std::thread::sleep(std::time::Duration::from_millis(200));
    if alive() {
        return Err(format!("could not stop the agent (pid {pid})"));
    }
    Ok(())
}
