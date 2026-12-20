use super::run::{run, run_output};

pub struct WorktreeEntry {
    pub path: std::path::PathBuf,
    pub branch: Option<String>, // short name e.g. "feature/login", None if detached
}

/// Every worktree, the main one first, leaving out the hidden ones in which
/// `update --resolve` has an agent resolve conflicts: no other command may
/// see, switch to or remove those.
pub fn list_worktrees() -> Result<Vec<WorktreeEntry>, String> {
    let hidden = hidden_worktree_roots();
    Ok(list_all_worktrees()?
        .into_iter()
        .filter(|wt| !hidden.iter().any(|root| wt.path.starts_with(root)))
        .collect())
}

/// The repository's git directory shared by all worktrees, as an absolute
/// path.
pub fn git_common_dir() -> Result<std::path::PathBuf, String> {
    run_output(&["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .map(|s| std::path::PathBuf::from(s.trim()))
}

/// Where hidden resolution worktrees live, as git reports it and with
/// symlinks resolved, since either may show up in `git worktree list`.
fn hidden_worktree_roots() -> Vec<std::path::PathBuf> {
    let Ok(common) = git_common_dir() else {
        return Vec::new();
    };
    let root = common.join("mate").join("resolve");
    let mut roots = vec![root.clone()];
    if let Ok(canonical) = std::fs::canonicalize(&root)
        && canonical != root
    {
        roots.push(canonical);
    }
    roots
}

fn list_all_worktrees() -> Result<Vec<WorktreeEntry>, String> {
    let stdout = run_output(&["worktree", "list", "--porcelain"])?;
    let mut worktrees = Vec::new();
    let mut current_path: Option<std::path::PathBuf> = None;
    let mut current_branch: Option<String> = None;

    for line in stdout.lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            if let Some(p) = current_path.take() {
                worktrees.push(WorktreeEntry {
                    path: p,
                    branch: current_branch.take(),
                });
            }
            current_path = Some(std::path::PathBuf::from(path));
            current_branch = None;
        } else if let Some(refs) = line.strip_prefix("branch refs/heads/") {
            current_branch = Some(refs.to_string());
        }
    }
    if let Some(p) = current_path {
        worktrees.push(WorktreeEntry {
            path: p,
            branch: current_branch,
        });
    }
    Ok(worktrees)
}

pub fn find_main_worktree() -> Result<std::path::PathBuf, String> {
    list_worktrees()?
        .into_iter()
        .next()
        .map(|wt| wt.path)
        .ok_or_else(|| "could not determine main worktree path".to_string())
}

pub fn current_worktree_root() -> Result<std::path::PathBuf, String> {
    run_output(&["rev-parse", "--show-toplevel"]).map(|s| std::path::PathBuf::from(s.trim()))
}

pub fn is_main_worktree() -> Result<bool, String> {
    let current = current_worktree_root()?;
    let main = find_main_worktree()?;
    Ok(current == main)
}

pub fn read_worktree_root() -> Result<std::path::PathBuf, String> {
    let value = super::config::read_string("mate.worktreeRoot").ok_or(
        "mate.worktreeRoot is not configured; set it with: git config mate.worktreeRoot <path>"
            .to_string(),
    )?;
    Ok(expand_tilde(&value))
}

pub fn expand_tilde(path: &str) -> std::path::PathBuf {
    if let Some(rest) = path.strip_prefix("~/")
        && let Ok(home) = std::env::var("HOME")
    {
        return std::path::PathBuf::from(home).join(rest);
    }
    std::path::PathBuf::from(path)
}

pub fn worktree_path(branch: &str) -> Result<std::path::PathBuf, String> {
    let main_wt = find_main_worktree()?;
    let root = read_worktree_root()?;
    let project_name = main_wt
        .file_name()
        .ok_or("main worktree path has no directory name")?
        .to_str()
        .ok_or("main worktree directory name is not valid UTF-8")?;
    Ok(root.join(project_name).join(branch))
}

pub fn add_worktree(
    wt_path: &std::path::Path,
    extra_args: &[&str],
) -> Result<std::path::PathBuf, String> {
    if let Some(parent) = wt_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create directories {}: {e}", parent.display()))?;
    }
    let wt_path_str = wt_path.to_str().ok_or("worktree path is not valid UTF-8")?;
    let mut args = vec!["worktree", "add", wt_path_str];
    args.extend_from_slice(extra_args);
    run(&args)?;
    Ok(std::fs::canonicalize(wt_path).unwrap_or_else(|_| wt_path.to_path_buf()))
}

pub fn remove_worktree(path: &std::path::Path, force: bool) -> Result<(), String> {
    let path_str = path.to_str().ok_or("worktree path is not valid UTF-8")?;
    if force {
        run(&["worktree", "remove", "--force", path_str])
    } else {
        run(&["worktree", "remove", path_str])
    }
}

pub fn prune_worktrees() -> Result<(), String> {
    run(&["worktree", "prune"])
}

pub fn is_worktree_clean(path: &str) -> Result<bool, String> {
    run_output(&["-C", path, "status", "--porcelain"]).map(|o| o.is_empty())
}

/// The git operation left unfinished in the worktree at `path`, if any
/// (e.g. a rebase stopped at a conflict).
pub fn operation_in_progress(path: &str) -> Option<&'static str> {
    // Each name is also the git command that aborts it.
    [
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ]
    .into_iter()
    .find(|(name, _)| git_path(path, name).is_some_and(|p| p.exists()))
    .map(|(_, operation)| operation)
}

/// The branch being rebased in the worktree at `path`. Mid-rebase, git lists
/// the worktree as detached, so `worktree_for_branch` won't find it.
pub fn branch_being_rebased(path: &str) -> Option<String> {
    ["rebase-merge/head-name", "rebase-apply/head-name"]
        .into_iter()
        .filter_map(|name| git_path(path, name))
        .find_map(|file| std::fs::read_to_string(file).ok())
        .and_then(|name| name.trim().strip_prefix("refs/heads/").map(str::to_string))
}

fn git_path(path: &str, name: &str) -> Option<std::path::PathBuf> {
    let resolved = run_output(&["-C", path, "rev-parse", "--git-path", name]).ok()?;
    Some(std::path::Path::new(path).join(resolved.trim()))
}

pub fn worktree_for_branch<'a>(
    branch: &str,
    worktrees: &'a [WorktreeEntry],
) -> Option<&'a WorktreeEntry> {
    worktrees
        .iter()
        .find(|wt| wt.branch.as_deref() == Some(branch))
}

/// The worktree `branch` is checked out in, or being rebased in.
pub fn worktree_of_branch<'a>(
    branch: &str,
    worktrees: &'a [WorktreeEntry],
) -> Option<&'a WorktreeEntry> {
    worktree_for_branch(branch, worktrees).or_else(|| {
        worktrees.iter().find(|wt| {
            wt.branch.is_none()
                && wt.path.to_str().and_then(branch_being_rebased).as_deref() == Some(branch)
        })
    })
}

/// Abort the `operation` (as named by [`operation_in_progress`]) left
/// unfinished in the worktree at `path`, putting it back where it started.
pub fn abort_operation(path: &str, operation: &str) -> Result<(), String> {
    run(&["-C", path, operation, "--abort"])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OperationTarget {
    MainWorktree,
    LinkedWorktree,
}

impl OperationTarget {
    fn from_config_value(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "main" => Some(Self::MainWorktree),
            "linked" => Some(Self::LinkedWorktree),
            _ => None,
        }
    }
}

pub fn default_operation_target() -> Result<OperationTarget, String> {
    match super::config::read_string("mate.defaultBranchMode") {
        Some(value) => OperationTarget::from_config_value(&value).ok_or_else(|| {
            format!(
                "invalid value for mate.defaultBranchMode: {value:?}; expected 'main' or 'linked'"
            )
        }),
        None => Ok(OperationTarget::MainWorktree),
    }
}

pub fn resolve_operation_target(
    main_worktree: bool,
    linked_worktree: bool,
) -> Result<OperationTarget, String> {
    if main_worktree {
        return Ok(OperationTarget::MainWorktree);
    }
    if linked_worktree {
        return Ok(OperationTarget::LinkedWorktree);
    }
    default_operation_target()
}
