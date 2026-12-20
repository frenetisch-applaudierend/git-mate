//! Resolve a conflicting update in a hidden worktree: start the rebase or
//! merge there, let the agent finish it, and save the result as a pending
//! resolution.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::git::git_output;
use crate::llm::Operation;

use super::checks::Finding;
use super::classify::Commit;
use super::state::{BaseSnapshot, Paths, RefChange, ResolvedBy, State, StoredStatus};
use super::workspace::{self, Started};

/// A branch whose update conflicted, as `update` found it.
pub struct Request<'a> {
    pub branch: &'a str,
    pub operation: Operation,
    /// The base as the user knows it, e.g. `main` or `origin/main`.
    pub base: &'a str,
    /// The base commit `update` found conflicting.
    pub base_tip: &'a str,
    pub boundary: &'a str,
    pub old_tip: &'a str,
    /// Where to copy ignored local config files from.
    pub config_from: &'a Path,
    /// The merge commit's message, as a conflict-free update writes it.
    pub merge_message: &'a str,
    pub llm: &'a crate::llm::Config,
}

pub enum Outcome {
    /// Saved as a resolution to review.
    Saved(Box<Report>),
    /// Nothing could be started; nothing was left behind.
    NotStarted(String),
}

/// A resolution as `--json` reports it.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub branch: String,
    pub status: &'static str,
    pub strategy: Operation,
    pub base: String,
    pub worktree: PathBuf,
    pub provider: String,
    pub resolved_by: ResolvedBy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub old_tip: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_tip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// What became of each commit; empty while the agent runs.
    pub commits: Vec<Commit>,
    pub warnings: Vec<Finding>,
    pub failures: Vec<Finding>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refs_changed: Vec<RefChange>,
    /// `auto`: `update --resolve=auto` accepted it (status `accepted`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accepted: Option<&'static str>,
}

pub fn report(state: &State) -> Result<Report, String> {
    let status = state.status();
    // While the agent works, the worktree is whatever it is in the middle
    // of: there is nothing to check yet.
    let review = if status.agent_alive() {
        None
    } else {
        Some(super::checks::review(state)?)
    };
    let paths = state.paths()?;
    let (head, summary, commits, warnings, failures) = match review {
        Some(r) => (r.head, r.summary, r.commits, r.warnings, r.failures),
        None => (None, None, Vec::new(), Vec::new(), Vec::new()),
    };
    Ok(Report {
        branch: state.branch.clone(),
        status: status.as_str(),
        strategy: state.strategy,
        base: state.base.branch.clone(),
        worktree: paths.worktree,
        provider: state.provider.clone(),
        resolved_by: state.resolved_by,
        duration_ms: state.duration_ms,
        old_tip: state.old_tip.clone(),
        new_tip: head,
        summary,
        commits,
        warnings,
        failures,
        refs_changed: state.refs_changed.clone(),
        accepted: None,
    })
}

pub fn resolve(req: &Request) -> Result<Outcome, String> {
    let paths = Paths::of(req.branch)?;
    let mut state = State::new(
        req.branch,
        req.operation,
        BaseSnapshot {
            branch: req.base.to_string(),
            tip: req.base_tip.to_string(),
            boundary: req.boundary.to_string(),
        },
        req.old_tip,
        req.llm.provider.name(),
        ResolvedBy::Agent,
    );
    state.pid = Some(std::process::id());
    state.pid_started_at = super::state::process_started_at(std::process::id());

    // Written before anything else, so that whatever happens from here on,
    // the hidden worktree belongs to a resolution that can be rejected.
    if let Err(e) = std::fs::create_dir_all(&paths.dir)
        .map_err(|e| format!("failed to create {}: {e}", paths.dir.display()))
        .and_then(|()| state.save())
        .and_then(|()| workspace::create(&paths, req.old_tip, req.config_from))
    {
        let _ = workspace::remove(&paths);
        return Ok(Outcome::NotStarted(e));
    }

    let message = req.merge_message;
    match workspace::start(
        &paths.worktree,
        req.operation,
        req.base_tip,
        req.boundary,
        message,
    ) {
        Ok(Started::Stopped) => {}
        Ok(Started::Finished) => {
            state.resolved_by = ResolvedBy::Git;
            return finish(state).map(|r| Outcome::Saved(Box::new(r)));
        }
        Ok(Started::Failed(e)) | Err(e) => {
            workspace::remove(&paths)?;
            return Ok(Outcome::NotStarted(e));
        }
    }

    state.refs_before = watched_refs()?;
    state.save()?;
    let prompt = prompt(req, &paths)?;
    let mut invocation = req.llm.invocation(&prompt, &paths.summary);
    // `git rebase --continue` and `git commit` must not wait for an editor
    // nobody can see.
    invocation
        .env
        .push(("GIT_EDITOR".to_string(), "true".to_string()));
    let agent = match invocation.spawn(&paths.worktree, &paths.log) {
        Ok(agent) => agent,
        Err(e) => {
            workspace::remove(&paths)?;
            return Ok(Outcome::NotStarted(e));
        }
    };
    state.agent_pid = Some(agent.pid());
    state.agent_started_at = super::state::process_started_at(agent.pid());
    state.save()?;

    let run = agent.wait()?;
    state.duration_ms = Some(u64::try_from(run.duration.as_millis()).unwrap_or(u64::MAX));
    state.agent_exit_code = run.exit_code;
    state.refs_changed = refs_changed(&state.refs_before, &watched_refs()?, state.started_at)?;
    finish(state).map(|r| Outcome::Saved(Box::new(r)))
}

/// Check the result and save it for review.
fn finish(mut state: State) -> Result<Report, String> {
    let review = super::checks::review(&state)?;
    state.status = if review.acceptable() {
        StoredStatus::Pending
    } else {
        StoredStatus::Failed
    };
    state.save()?;
    report(&state)
}

fn prompt(req: &Request, paths: &Paths) -> Result<String, String> {
    let range = format!("{}..{}", req.boundary, req.old_tip);
    let log = git_output(&["log", "--reverse", "--format=%H%x00%s", &range])?;
    let commits: Vec<crate::llm::OriginalCommit> = log
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .map(|(sha, subject)| crate::llm::OriginalCommit {
            sha: sha.to_string(),
            subject: subject.to_string(),
        })
        .collect();
    let main = crate::git::find_main_worktree()?;
    let repo = main
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("repository");
    Ok(crate::llm::resolve_prompt(&crate::llm::ResolveContext {
        repo,
        branch: req.branch,
        base: req.base,
        operation: req.operation,
        commits: &commits,
        summary_file: &paths.summary,
    }))
}

/// Every ref the agent could plausibly touch and is told not to: branches,
/// tags, the stash, and remote-tracking refs (a push moves those).
fn watched_refs() -> Result<BTreeMap<String, String>, String> {
    let output = git_output(&[
        "for-each-ref",
        "--format=%(refname)%00%(objectname)",
        "refs/heads",
        "refs/tags",
        "refs/stash",
        "refs/remotes",
    ])?;
    Ok(output
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .map(|(name, sha)| (name.to_string(), sha.to_string()))
        .collect())
}

/// The watched refs that moved between `before` and `after`. A
/// remote-tracking ref only counts if a push since `since` (unix seconds)
/// moved it: a fetch (an IDE's, say) is none of the agent's doing.
fn refs_changed(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    since: u64,
) -> Result<Vec<RefChange>, String> {
    let mut names: Vec<&String> = before.keys().chain(after.keys()).collect();
    names.sort();
    names.dedup();
    let mut changed = Vec::new();
    for name in names {
        let (old, new) = (before.get(name), after.get(name));
        if old == new {
            continue;
        }
        if name.starts_with("refs/remotes/") && !pushed_since(name, since)? {
            continue;
        }
        changed.push(RefChange {
            name: name.clone(),
            before: old.cloned(),
            after: new.cloned(),
        });
    }
    Ok(changed)
}

/// Whether the reflog of `refname` has an `update by push` since `since`.
fn pushed_since(refname: &str, since: u64) -> Result<bool, String> {
    // A ref deleted by a push has no reflog left; count it.
    let Ok(log) = git_output(&[
        "reflog",
        "show",
        "--date=unix",
        "--format=%gd%x00%gs",
        refname,
    ]) else {
        return Ok(true);
    };
    Ok(log.lines().any(|line| {
        let Some((selector, message)) = line.split_once('\0') else {
            return false;
        };
        let time = selector
            .rsplit_once("@{")
            .and_then(|(_, t)| t.strip_suffix('}'))
            .and_then(|t| t.parse::<u64>().ok());
        message.starts_with("update by push") && time.is_some_and(|t| t >= since)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn refs_changed_lists_moved_created_and_deleted_local_refs() {
        let before = refs(&[
            ("refs/heads/main", "a"),
            ("refs/heads/gone", "b"),
            ("refs/tags/v1", "c"),
        ]);
        let after = refs(&[
            ("refs/heads/main", "a2"),
            ("refs/stash", "s"),
            ("refs/tags/v1", "c"),
        ]);
        let changed = refs_changed(&before, &after, 0).unwrap();
        let names: Vec<&str> = changed.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["refs/heads/gone", "refs/heads/main", "refs/stash"]);
        assert_eq!(changed[0].after, None);
        assert_eq!(changed[2].before, None);
    }
}
