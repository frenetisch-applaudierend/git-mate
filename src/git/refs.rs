use super::run::{run, run_output};

pub fn resolve_ref(refname: &str) -> Result<String, String> {
    run_output(&["rev-parse", refname]).map(|s| s.trim().to_string())
}

/// Whether `rev` names a commit (a branch, tag, or any other revision).
pub fn commit_exists(rev: &str) -> bool {
    std::process::Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ])
        .output()
        .is_ok_and(|o| o.status.success())
}

pub fn is_ancestor(ancestor: &str, descendant: &str) -> Result<bool, String> {
    // exit 0 = is ancestor, exit 1 = is not ancestor; both are valid outcomes
    let output = std::process::Command::new("git")
        .args(["merge-base", "--is-ancestor", ancestor, descendant])
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    Ok(output.status.success())
}

pub fn update_ref(refname: &str, new_sha: &str) -> Result<(), String> {
    run(&["update-ref", refname, new_sha])
}

/// Move `refname` to `new_sha`, but only if it still points at `old_sha`,
/// recording `reason` in the reflog.
pub fn update_ref_from(
    refname: &str,
    new_sha: &str,
    old_sha: &str,
    reason: &str,
) -> Result<(), String> {
    run(&["update-ref", "-m", reason, refname, new_sha, old_sha])
}

/// Number of commits reachable from `to` but not from `from`.
pub fn count_commits(from: &str, to: &str) -> Result<usize, String> {
    let output = run_output(&["rev-list", "--count", &format!("{from}..{to}")])?;
    output
        .trim()
        .parse()
        .map_err(|e| format!("unexpected `git rev-list --count` output: {e}"))
}

/// Number of commits reachable from `to` but from none of `from`.
pub fn count_commits_not_in(from: &[&str], to: &str) -> Result<usize, String> {
    let mut args = vec!["rev-list", "--count", to, "--not"];
    args.extend_from_slice(from);
    let output = run_output(&args)?;
    output
        .trim()
        .parse()
        .map_err(|e| format!("unexpected `git rev-list --count` output: {e}"))
}

/// Whether local `branch` contained `sha` at some point, as far as its reflog
/// goes back.
pub fn was_in_branch(sha: &str, branch: &str) -> Result<bool, String> {
    let output = run_output(&[
        "reflog",
        "show",
        "--format=%H",
        &format!("refs/heads/{branch}"),
    ])?;
    let mut seen = std::collections::HashSet::new();
    for tip in output.lines().filter(|tip| seen.insert(*tip)) {
        if is_ancestor(sha, tip)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The abbreviated hash and subject line of `rev`.
pub fn commit_summary(rev: &str) -> Result<(String, String), String> {
    let output = run_output(&["log", "-1", "--format=%h%x00%s", rev])?;
    let (short, subject) = output
        .trim_end()
        .split_once('\0')
        .unwrap_or((output.trim(), ""));
    Ok((short.to_string(), subject.to_string()))
}
