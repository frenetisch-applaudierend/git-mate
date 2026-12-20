//! `update --resolve`: hand a conflicting branch to a coding agent, and keep
//! branches with a resolution under review (and the branches stacked on
//! them) out of the update.

use super::update_report::{Strategy, UpdateOutcome};

/// What `--resolve` does with a conflict.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResolveMode {
    /// Let the agent resolve it, and keep the result for review with
    /// `git mate resolve`.
    Review,
    /// Let the agent resolve it, and accept the result on its own unless
    /// something came up: dropped commits, an agent that failed or wrote no
    /// summary, or refs that moved during the run (other branch activity
    /// meanwhile, yours included, keeps the result pending for review).
    Auto,
}

/// Who resolves conflicts, and what becomes of the result.
pub struct Resolver {
    pub mode: ResolveMode,
    pub llm: crate::llm::Config,
}

/// `--resolve[=<mode>]` and `--no-resolve` win, then `mate.update.resolve`,
/// then no resolving.
pub fn mode(resolve: Option<ResolveMode>, no_resolve: bool) -> Result<Option<ResolveMode>, String> {
    if resolve.is_some() {
        return Ok(resolve);
    }
    if no_resolve {
        return Ok(None);
    }
    let Some(value) = crate::git::config::read_string("mate.update.resolve") else {
        return Ok(None);
    };
    match value.to_ascii_lowercase().as_str() {
        "false" | "no" | "off" | "0" => Ok(None),
        "review" => Ok(Some(ResolveMode::Review)),
        "auto" => Ok(Some(ResolveMode::Auto)),
        _ => Err(format!(
            "invalid value for mate.update.resolve: {value:?}; expected \"false\", \"review\" or \"auto\""
        )),
    }
}

/// Why `branch` may not be updated, and what to run about it, if it has a
/// resolution.
pub fn frozen(branch: &str) -> Result<Option<(String, Option<String>)>, String> {
    let Some(state) = crate::resolution::blocking(branch)? else {
        return Ok(None);
    };
    let status = state.status();
    Ok(Some((
        format!("its resolution is {}", status.as_str()),
        hint(branch, status),
    )))
}

/// Whether `parent` keeps the branches stacked on it from updating: it has a
/// resolution, or got one in this run (`waiting`).
pub fn waiting_for(
    parent: &str,
    waiting: &std::collections::HashSet<String>,
) -> Result<bool, String> {
    Ok(waiting.contains(parent) || crate::resolution::blocking(parent)?.is_some())
}

/// What to run next for a resolution in `status`.
pub fn hint(branch: &str, status: crate::resolution::Status) -> Option<String> {
    use crate::resolution::Status;
    match status {
        Status::Pending | Status::Failed => Some(format!("git mate resolve show {branch}")),
        Status::Orphaned => Some(format!("git mate resolve reject {branch}")),
        Status::Running => None,
    }
}

/// A conflict `update` ran into.
pub struct Conflict<'a> {
    pub branch: &'a str,
    pub base: &'a crate::git::Base,
    pub base_ref: &'a str,
    pub base_tip: &'a str,
    pub old_tip: &'a str,
    pub strategy: Strategy,
    /// Where the branch is checked out, if anywhere.
    pub worktree: Option<&'a str>,
    /// Why it was skipped, and how to resolve it by hand, if the agent
    /// can't even start.
    pub reason: String,
    pub hint: String,
}

/// Have the agent resolve `conflict` in a hidden worktree, and report the
/// pending resolution, or, with `auto` and nothing to look at, accept it.
pub fn resolve(
    mut outcome: UpdateOutcome,
    conflict: Conflict,
    resolver: &Resolver,
) -> UpdateOutcome {
    let llm = &resolver.llm;
    let config_from = match conflict.worktree {
        Some(path) => std::path::PathBuf::from(path),
        None => match crate::git::find_main_worktree() {
            Ok(path) => path,
            Err(e) => return outcome.failed(e),
        },
    };
    let base = &conflict.base.branch;
    let merge_message = if conflict.base_ref.starts_with("refs/remotes/") {
        format!(
            "Merge remote-tracking branch '{base}' into {}",
            conflict.branch
        )
    } else {
        format!("Merge branch '{base}' into {}", conflict.branch)
    };
    let request = crate::resolution::Request {
        branch: conflict.branch,
        operation: match conflict.strategy {
            Strategy::Rebase => crate::llm::Operation::Rebase,
            Strategy::Merge => crate::llm::Operation::Merge,
        },
        base,
        base_tip: conflict.base_tip,
        boundary: &conflict.base.boundary,
        old_tip: conflict.old_tip,
        config_from: &config_from,
        merge_message: &merge_message,
        llm,
    };
    match crate::resolution::resolve(&request) {
        Ok(crate::resolution::Outcome::Saved(report)) => {
            let status = if report.status == "pending" {
                crate::resolution::Status::Pending
            } else {
                crate::resolution::Status::Failed
            };
            outcome.action = "resolved";
            outcome.hint = hint(conflict.branch, status);
            if status == crate::resolution::Status::Failed {
                let reasons: Vec<&str> =
                    report.failures.iter().map(|f| f.message.as_str()).collect();
                outcome.reason = Some(format!(
                    "{}; the agent left it unfinished: {}",
                    conflict.reason,
                    reasons.join("; ")
                ));
            }
            outcome.resolution = Some(*report);
            if resolver.mode == ResolveMode::Auto && status == crate::resolution::Status::Pending {
                auto_accept(&mut outcome, conflict.strategy);
            }
            outcome
        }
        Ok(crate::resolution::Outcome::NotStarted(e)) => outcome.skipped(
            format!("{}; could not hand it to the agent: {e}", conflict.reason),
            Some(conflict.hint),
        ),
        Err(e) => outcome.failed(e),
    }
}

/// Accept the resolution in `outcome` if nothing came up that a person
/// should look at; otherwise it stays pending, as with `review`.
fn auto_accept(outcome: &mut UpdateOutcome, strategy: Strategy) {
    let Some(resolution) = outcome.resolution.as_mut() else {
        return;
    };
    if !resolution.warnings.is_empty() || !resolution.failures.is_empty() {
        return;
    }
    match crate::resolution::accept(&resolution.branch) {
        Ok(accepted) => {
            resolution.status = "accepted";
            resolution.accepted = Some("auto");
            resolution.new_tip = Some(accepted.new_tip);
            outcome.action = match strategy {
                Strategy::Rebase => "rebased",
                Strategy::Merge => "merged",
            };
            outcome.hint = None;
            outcome.stash_kept = accepted.stash_kept;
        }
        Err(e) => {
            outcome.reason = Some(format!("could not accept it on its own: {}", e.message()));
        }
    }
}
