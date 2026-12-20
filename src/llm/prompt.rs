//! The prompt that asks an agent to finish a conflicted rebase or merge.

use std::fmt::Write;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Operation {
    Rebase,
    Merge,
}

impl Operation {
    pub fn noun(self) -> &'static str {
        match self {
            Operation::Rebase => "rebase",
            Operation::Merge => "merge",
        }
    }
}

/// A commit of the branch before the update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginalCommit {
    pub sha: String,
    pub subject: String,
}

/// What the agent needs to know about the stopped operation.
#[derive(Debug, Clone)]
pub struct ResolveContext<'a> {
    /// The repository's name, e.g. the main worktree's directory name.
    pub repo: &'a str,
    pub branch: &'a str,
    /// The base as the user knows it, e.g. `main` or `origin/main`.
    pub base: &'a str,
    pub operation: Operation,
    /// Oldest first.
    pub commits: &'a [OriginalCommit],
    pub summary_file: &'a Path,
}

pub fn resolve_prompt(ctx: &ResolveContext) -> String {
    let op = ctx.operation.noun();
    let mut p = String::new();

    let _ = writeln!(
        p,
        "You are in a temporary git worktree of the repository `{}`, with a detached HEAD.",
        ctx.repo
    );
    match ctx.operation {
        Operation::Rebase => {
            let _ = writeln!(
                p,
                "git-mate started rebasing branch `{}` onto `{}`, and the rebase stopped at a conflict.",
                ctx.branch, ctx.base
            );
        }
        Operation::Merge => {
            let _ = writeln!(
                p,
                "git-mate started merging `{}` into branch `{}`, and the merge stopped at a conflict.",
                ctx.base, ctx.branch
            );
        }
    }
    let _ = writeln!(p, "The branch's commits before the {op}, oldest first:");
    for commit in ctx.commits {
        let short = commit.sha.get(..7).unwrap_or(&commit.sha);
        let _ = writeln!(p, "  {short} {}", commit.subject);
    }

    let _ = write!(
        p,
        "
Task: finish the {op}.
- Resolve every conflict, preserving the intent of both sides.
- You may amend commits, add commits, and fix code that breaks without a textual conflict.
- Follow the project's conventions (AGENTS.md, CLAUDE.md, CONTRIBUTING and the like).
- Run the checks the project uses (build, tests, lints) if practical. This worktree starts \
with no build output, so a build may be slow: run the checks you need, not every one.
- When you are done, no {op} may be in progress and the worktree must be clean: everything \
is committed.

Rules:
- Never push, to any remote.
- Do not create, move or delete other branches or tags, and do not touch the stash.
- Do not abort the {op}.
- Do not skip a commit (`git rebase --skip`) unless its changes are already in `{base}`; \
if you do, say so in the summary.

Summary: write a summary to {summary} (its path is also in $GIT_MATE_SUMMARY_FILE). Plain \
text, at most about 6 short lines, for a reviewer who sees the commit list and can open the \
diffs. Cover: for each real conflict, which intent was kept and how; changes outside \
conflicts and why; commits added, dropped or squashed and why; checks run and their results \
(or that none were run); anything you are unsure about. Leave out what went as expected.
",
        base = ctx.base,
        summary = ctx.summary_file.display(),
    );
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(operation: Operation) -> String {
        let commits = [
            OriginalCommit {
                sha: "a1b2c3d4e5f6".to_string(),
                subject: "Add parser skeleton".to_string(),
            },
            OriginalCommit {
                sha: "d4e5f6a".to_string(),
                subject: "Use new config API".to_string(),
            },
        ];
        resolve_prompt(&ResolveContext {
            repo: "git-mate",
            branch: "feature-x",
            base: "origin/main",
            operation,
            commits: &commits,
            summary_file: Path::new("/repo/.git/mate/resolve/feature-x/summary.txt"),
        })
    }

    #[test]
    fn rebase_prompt_names_branch_base_and_commits() {
        let p = prompt(Operation::Rebase);
        assert!(
            p.contains("rebasing branch `feature-x` onto `origin/main`"),
            "{p}"
        );
        assert!(p.contains("  a1b2c3d Add parser skeleton\n"), "{p}");
        assert!(p.contains("  d4e5f6a Use new config API\n"), "{p}");
        assert!(p.contains("Task: finish the rebase."), "{p}");
        assert!(p.contains("Do not abort the rebase."), "{p}");
    }

    #[test]
    fn merge_prompt_names_the_merge() {
        let p = prompt(Operation::Merge);
        assert!(
            p.contains("merging `origin/main` into branch `feature-x`"),
            "{p}"
        );
        assert!(p.contains("Task: finish the merge."), "{p}");
    }

    #[test]
    fn prompt_forbids_push_and_names_the_summary_file() {
        let p = prompt(Operation::Rebase);
        assert!(p.contains("Never push"), "{p}");
        assert!(
            p.contains("unless its changes are already in `origin/main`"),
            "{p}"
        );
        assert!(
            p.contains("/repo/.git/mate/resolve/feature-x/summary.txt"),
            "{p}"
        );
        assert!(p.contains("$GIT_MATE_SUMMARY_FILE"), "{p}");
    }
}
