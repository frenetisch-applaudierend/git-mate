//! Fetching before `git mate update`: only the branches it updates and the
//! ones they are based on, and how those compare to their remotes.

use std::collections::HashMap;

/// How a local branch compares to its freshly fetched upstream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Relation {
    /// The same, or only local commits on top.
    Current,
    /// The upstream has this many commits more, and nothing is missing there.
    Behind(usize),
    /// Both have commits of their own, but the upstream's are all (rewritten
    /// copies of) commits the local branch has or once had.
    Rewritten,
    /// The upstream has commits the local branch never had.
    Diverged,
}

/// A branch that was compared to its upstream.
#[derive(Clone, Debug)]
pub struct Fetched {
    /// Short name, e.g. `origin/main`.
    pub upstream: String,
    /// The upstream's tip.
    pub sha: String,
    pub relation: Relation,
}

/// What fetching found, by local branch name. Branches without an upstream
/// of the same name on a remote are left out.
#[derive(Default)]
pub struct Fetch {
    /// Whether a remote was contacted.
    pub fetched: bool,
    branches: HashMap<String, Fetched>,
}

impl Fetch {
    pub fn get(&self, branch: &str) -> Option<&Fetched> {
        self.branches.get(branch)
    }

    /// The upstream to use in place of `branch`, if `branch` is behind it.
    pub fn newer_upstream(&self, branch: &str) -> Option<&Fetched> {
        self.get(branch)
            .filter(|f| matches!(f.relation, Relation::Behind(_)))
    }

    /// Forget how `branch` compares to its upstream if that is `upstream`.
    pub fn forget_upstream(&mut self, branch: &str, upstream: &str) {
        if self.get(branch).is_some_and(|f| f.upstream == upstream) {
            self.branches.remove(branch);
        }
    }

    /// The local branch `newer_upstream` gave `upstream` for.
    pub fn local_name(&self, upstream: &str) -> Option<&str> {
        self.branches
            .iter()
            .find(|(_, f)| f.upstream == upstream && matches!(f.relation, Relation::Behind(_)))
            .map(|(branch, _)| branch.as_str())
    }
}

/// `--fetch` and `--no-fetch` win, then `mate.update.fetch`, then fetch.
pub fn enabled(fetch: bool, no_fetch: bool) -> Result<bool, String> {
    if fetch || no_fetch {
        return Ok(fetch);
    }
    Ok(crate::git::config::read_bool("mate.update.fetch")?.unwrap_or(true))
}

/// Fetch the upstreams of `names` (local branches, or remote-tracking ones
/// such as `origin/main`) and compare the local branches to them. Nothing but
/// their remote-tracking branches changes.
///
/// An upstream with another name is not the branch's own remote copy (say, a
/// topic branch tracking `origin/main`), so it is not looked at.
pub fn fetch(names: &[String]) -> Result<Fetch, String> {
    let upstreams = crate::git::list_remote_upstreams()?;
    let remotes = crate::git::list_remotes()?;
    let mut local = Vec::new();
    let mut wanted: Vec<crate::git::RemoteBranch> = Vec::new();
    for name in names {
        let remote_branch = if crate::git::commit_exists(&format!("refs/heads/{name}")) {
            let Some(upstream) = upstreams
                .get(name)
                .filter(|upstream| upstream.branch == *name)
            else {
                continue;
            };
            local.push((name, upstream.clone()));
            upstream.clone()
        } else {
            let Some(found) = remote_branch(name, &remotes) else {
                continue;
            };
            found
        };
        if !wanted.contains(&remote_branch) {
            wanted.push(remote_branch);
        }
    }

    let mut by_remote: Vec<(&str, Vec<&crate::git::RemoteBranch>)> = Vec::new();
    for branch in &wanted {
        match by_remote.iter_mut().find(|(r, _)| *r == branch.remote) {
            Some((_, branches)) => branches.push(branch),
            None => by_remote.push((&branch.remote, vec![branch])),
        }
    }
    // Upstreams that exist on their remote. One that doesn't was never
    // pushed or has been deleted, which is no reason to fail.
    let mut existing: Vec<&crate::git::RemoteBranch> = Vec::new();
    for (remote, branches) in &by_remote {
        crate::output::info(&format!("Fetching from {remote}"));
        existing.extend(
            crate::git::fetch_branches(remote, branches)
                .map_err(|e| format!("{e}\nuse --no-fetch to update without fetching"))?,
        );
    }

    let mut result = Fetch {
        fetched: !by_remote.is_empty(),
        ..Default::default()
    };
    for (name, upstream) in &local {
        if !existing.contains(&upstream) {
            continue;
        }
        let sha = crate::git::resolve_ref(&upstream.tracking_ref)?;
        result.branches.insert(
            name.to_string(),
            Fetched {
                upstream: upstream.short_name().to_string(),
                relation: relation(name, &sha)?,
                sha,
            },
        );
    }
    Ok(result)
}

/// The branch on a remote that the remote-tracking branch `name` follows.
fn remote_branch(name: &str, remotes: &[String]) -> Option<crate::git::RemoteBranch> {
    // Remote names may contain slashes: the longest match is the remote.
    let remote = remotes
        .iter()
        .filter(|r| {
            name.strip_prefix(r.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|r| r.len())?;
    Some(crate::git::RemoteBranch {
        remote: remote.clone(),
        branch: name[remote.len() + 1..].to_string(),
        tracking_ref: format!("refs/remotes/{name}"),
    })
}

fn relation(branch: &str, upstream_sha: &str) -> Result<Relation, String> {
    let tip = crate::git::resolve_ref(&format!("refs/heads/{branch}"))?;
    if crate::git::is_ancestor(upstream_sha, &tip)? {
        return Ok(Relation::Current);
    }
    if crate::git::is_ancestor(&tip, upstream_sha)? {
        return crate::git::count_commits(&tip, upstream_sha).map(Relation::Behind);
    }
    // Rebased copies have the same patches; amended or squashed commits
    // don't, but the reflog remembers having had them.
    if crate::git::patches_already_in(&tip, upstream_sha)?
        || crate::git::was_in_branch(upstream_sha, branch)?
    {
        return Ok(Relation::Rewritten);
    }
    Ok(Relation::Diverged)
}

/// What became of a base branch that differs from its upstream.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BaseOutcome {
    pub branch: String,
    pub upstream: String,
    /// `fast-forwarded`; `used-upstream` when that wasn't possible (see
    /// `reason`), so branches were updated from the upstream itself; or
    /// `diverged`, when the local branch was used as it is.
    pub action: &'static str,
    /// Commits the upstream had that the local branch didn't.
    pub commits: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Bring the base `branch` up to date with its upstream if it is only
/// behind. `None` if there is nothing to say about it.
pub fn refresh_base(
    branch: &str,
    fetched: &Fetched,
    worktrees: &[crate::git::WorktreeEntry],
    dry_run: bool,
) -> Result<Option<BaseOutcome>, String> {
    let outcome = |action, commits, reason| BaseOutcome {
        branch: branch.to_string(),
        upstream: fetched.upstream.clone(),
        action,
        commits,
        reason,
    };
    match fetched.relation {
        Relation::Current | Relation::Rewritten => Ok(None),
        Relation::Diverged => {
            let commits = crate::git::count_commits(&format!("refs/heads/{branch}"), &fetched.sha)?;
            Ok(Some(outcome("diverged", commits, None)))
        }
        Relation::Behind(commits) => {
            let blocked = if dry_run {
                None
            } else {
                fast_forward(branch, fetched, worktrees).err()
            };
            Ok(Some(match blocked {
                None => outcome("fast-forwarded", commits, None),
                Some(reason) => outcome("used-upstream", commits, Some(reason)),
            }))
        }
    }
}

/// Move `branch` to its upstream's tip, in its worktree if it has one so the
/// files follow. Fails, changing nothing, if uncommitted changes are in the
/// way.
pub fn fast_forward(
    branch: &str,
    fetched: &Fetched,
    worktrees: &[crate::git::WorktreeEntry],
) -> Result<(), String> {
    if let Some(worktree) = crate::git::worktree_of_branch(branch, worktrees) {
        let path = worktree
            .path
            .to_str()
            .ok_or("worktree path is not valid UTF-8")?;
        if let Some(operation) = crate::git::operation_in_progress(path) {
            return Err(format!("a {operation} is in progress in its worktree"));
        }
        return crate::git::merge_ff_only_in(path, &fetched.sha);
    }
    let refname = format!("refs/heads/{branch}");
    let tip = crate::git::resolve_ref(&refname)?;
    crate::git::update_ref_from(
        &refname,
        &fetched.sha,
        &tip,
        &format!("git-mate update: fast-forward to {}", fetched.upstream),
    )
}

/// Tell the user about bases that aren't simply up to date.
pub fn print_bases(bases: &[BaseOutcome], dry_run: bool) {
    use super::update_report::commits;
    for base in bases {
        let (branch, upstream) = (&base.branch, &base.upstream);
        let new = commits(base.commits);
        match base.action {
            "fast-forwarded" => {
                let would = if dry_run {
                    "Would fast-forward"
                } else {
                    "Fast-forwarded"
                };
                crate::output::info(&format!("{would} {branch} to {upstream} ({new})"));
            }
            "used-upstream" => {
                let reason = base.reason.as_deref().unwrap_or_default();
                let reason = reason.lines().next().unwrap_or_default();
                warn(&format!(
                    "could not fast-forward {branch}, using {upstream} instead: {reason}"
                ));
            }
            _ => warn(&format!(
                "{branch} has diverged from {upstream}, which has {new} it doesn't; using the local {branch}"
            )),
        }
    }
}

pub fn warn(message: &str) {
    eprintln!("{} {message}", console::style("warning:").yellow().bold());
}
