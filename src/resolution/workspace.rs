//! The hidden worktree a resolution happens in: created detached at the
//! branch's tip and locked, so that plain `git worktree prune` and `remove`
//! leave it alone.

use std::path::Path;

use crate::git::{git_output, run_git};
use crate::llm::Operation;

/// How starting the rebase or merge in the hidden worktree ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Started {
    /// It stopped partway, at a conflict (or at what rerere left to
    /// confirm): the agent finishes it.
    Stopped,
    /// It went through without stopping; no agent is needed.
    Finished,
    /// It could not start; the operation was undone.
    Failed(String),
}

/// Create the hidden worktree for `branch` at `old_tip` under `paths`, with
/// the ignored local config files of `config_from` (e.g. `.env`), which the
/// agent needs to run the project's checks.
pub fn create(
    paths: &super::state::Paths,
    old_tip: &str,
    config_from: &Path,
) -> Result<(), String> {
    std::fs::create_dir_all(&paths.dir)
        .map_err(|e| format!("failed to create {}: {e}", paths.dir.display()))?;
    let worktree = utf8(&paths.worktree)?;
    run_git(&[
        "worktree",
        "add",
        "--lock",
        "--reason",
        "git-mate resolve",
        "--detach",
        worktree,
        old_tip,
    ])?;
    crate::fs::copy_ignored_files_quietly(config_from, &paths.worktree)?;
    Ok(())
}

/// Start `operation` in the hidden worktree at `worktree`, always on SHAs,
/// never on ref names that may have moved: rebase the commits after
/// `boundary` onto `base_tip`, or merge `base_tip` in with `message`.
pub fn start(
    worktree: &Path,
    operation: Operation,
    base_tip: &str,
    boundary: &str,
    message: &str,
) -> Result<Started, String> {
    let path = utf8(worktree)?;
    let result = match operation {
        Operation::Rebase => run_git(&["-C", path, "rebase", "--onto", base_tip, boundary]),
        Operation::Merge => run_git(&["-C", path, "merge", "--no-edit", "-m", message, base_tip]),
    };
    Ok(match result {
        Ok(()) => Started::Finished,
        Err(_) if crate::git::operation_in_progress(path).is_some() => Started::Stopped,
        Err(e) => Started::Failed(e),
    })
}

/// Remove the hidden worktree and everything else of the resolution.
pub fn remove(paths: &super::state::Paths) -> Result<(), String> {
    if paths.worktree.exists() {
        let worktree = utf8(&paths.worktree)?;
        // Already unlocked, e.g. by an earlier attempt: not an error.
        let _ = run_git(&["worktree", "unlock", worktree]);
        run_git(&["worktree", "remove", "--force", worktree])?;
    }
    if paths.dir.exists() {
        std::fs::remove_dir_all(&paths.dir)
            .map_err(|e| format!("failed to remove {}: {e}", paths.dir.display()))?;
    }
    crate::git::prune_worktrees()
}

/// The commit the hidden worktree is at.
pub fn head(worktree: &Path) -> Result<String, String> {
    git_output(&["-C", utf8(worktree)?, "rev-parse", "HEAD"]).map(|s| s.trim().to_string())
}

pub fn utf8(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("path is not valid UTF-8: {}", path.display()))
}
