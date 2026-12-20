//! What keeps a resolution from being accepted (hard failures) or from
//! being accepted on its own (warnings). Everything derived from the hidden
//! worktree is recomputed each time, so manual fixes there count; the refs
//! that moved during the agent's run were stored when it exited.

use crate::git::{git_output, is_ancestor};
use crate::llm::Operation;

use super::state::{ResolvedBy, State};

/// One reason, with a code for `--json` callers.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub code: &'static str,
    pub message: String,
    /// The commits a `dropped` warning is about.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commits: Vec<DroppedCommit>,
}

impl Finding {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            commits: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DroppedCommit {
    pub original: String,
    pub subject: String,
}

/// The state of the hidden worktree, checked.
#[derive(Debug)]
pub struct Review {
    /// Where the hidden worktree is; `None` if it can't be read.
    pub head: Option<String>,
    pub failures: Vec<Finding>,
    pub warnings: Vec<Finding>,
    /// What the agent wrote, if anything.
    pub summary: Option<String>,
}

impl Review {
    pub fn acceptable(&self) -> bool {
        self.failures.is_empty() && self.head.is_some()
    }
}

pub fn review(state: &State) -> Result<Review, String> {
    let paths = state.paths()?;
    let summary = std::fs::read_to_string(&paths.summary)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut review = Review {
        head: None,
        failures: Vec::new(),
        warnings: Vec::new(),
        summary,
    };
    let worktree = super::workspace::utf8(&paths.worktree)?;
    if !paths.worktree.exists() {
        review.failures.push(Finding::new(
            "worktree-missing",
            format!("the hidden worktree {worktree} is gone"),
        ));
        return Ok(review);
    }

    if let Some(operation) = crate::git::operation_in_progress(worktree) {
        review.failures.push(Finding::new(
            "operation-in-progress",
            format!("a {operation} is still in progress in the hidden worktree"),
        ));
    }
    if !crate::git::is_worktree_clean(worktree)? {
        review.failures.push(Finding::new(
            "uncommitted-changes",
            "the hidden worktree has uncommitted changes",
        ));
    }
    let head = super::workspace::head(&paths.worktree)?;
    if !is_ancestor(&state.base.tip, &head)? {
        review.failures.push(Finding::new(
            "base-missing",
            format!("the result does not contain {}", state.base.branch),
        ));
    }
    match state.strategy {
        Operation::Merge => {
            if !first_parent_chain_contains(&head, &state.old_tip)? {
                review.failures.push(Finding::new(
                    "branch-commits-missing",
                    format!(
                        "the result does not keep {}'s commits on its first-parent line",
                        state.branch
                    ),
                ));
            }
        }
        Operation::Rebase => {
            let dropped = dropped_commits(state, &head)?;
            if !dropped.is_empty() {
                review.warnings.push(Finding {
                    commits: dropped,
                    ..Finding::new(
                        "dropped",
                        "commits of the branch are missing from the result, and their changes are not in the base",
                    )
                });
            }
        }
    }

    if !state.refs_changed.is_empty() {
        let names: Vec<&str> = state.refs_changed.iter().map(|c| c.name.as_str()).collect();
        review.warnings.push(Finding::new(
            "refs-changed",
            format!("refs changed while the agent ran: {}", names.join(", ")),
        ));
    }
    if state.resolved_by == ResolvedBy::Agent {
        match state.agent_exit_code {
            Some(0) => {}
            Some(code) => review.warnings.push(Finding::new(
                "agent-failed",
                format!("the agent exited with status {code}"),
            )),
            None if state.duration_ms.is_some() => review.warnings.push(Finding::new(
                "agent-failed",
                "the agent was killed by a signal",
            )),
            None => review
                .warnings
                .push(Finding::new("agent-failed", "the agent did not finish")),
        }
        if review.summary.is_none() {
            review
                .warnings
                .push(Finding::new("no-summary", "the agent wrote no summary"));
        }
    }
    review.head = Some(head);
    Ok(review)
}

fn first_parent_chain_contains(head: &str, commit: &str) -> Result<bool, String> {
    let chain = git_output(&["rev-list", "--first-parent", head])?;
    Ok(chain.lines().any(|c| c == commit))
}

/// The branch's original commits that are in the result neither as the
/// same patch nor under the same subject (a commit whose conflict was
/// resolved changes its patch), and whose patch is not in the base either:
/// rebase drops those on its own.
fn dropped_commits(state: &State, head: &str) -> Result<Vec<DroppedCommit>, String> {
    // `-` marks a commit whose patch HEAD has, the base's commits included.
    let cherry = git_output(&["cherry", head, &state.old_tip, &state.base.boundary])?;
    let candidates: Vec<&str> = cherry
        .lines()
        .filter_map(|line| line.strip_prefix("+ "))
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let range = format!("{}..{head}", state.base.tip);
    let subjects = git_output(&["log", "--format=%s", &range])?;
    let subjects: Vec<&str> = subjects.lines().collect();
    let mut dropped = Vec::new();
    for sha in candidates {
        let subject = git_output(&["log", "-1", "--format=%s", sha])?;
        let subject = subject.trim();
        if !subjects.contains(&subject) {
            dropped.push(DroppedCommit {
                original: sha.to_string(),
                subject: subject.to_string(),
            });
        }
    }
    Ok(dropped)
}
