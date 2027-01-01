use super::run::{run, run_output};

pub fn list_remote_tracking_refs() -> Result<Vec<String>, String> {
    let output = run_output(&["for-each-ref", "--format=%(refname:short)", "refs/remotes/"])?;
    Ok(output
        .lines()
        .filter(|s| !s.ends_with("/HEAD"))
        .map(|s| s.to_string())
        .collect())
}

pub fn list_remotes() -> Result<Vec<String>, String> {
    Ok(run_output(&["remote"])?
        .lines()
        .map(|s| s.to_string())
        .collect())
}

pub fn fetch(remote: &str) -> Result<(), String> {
    run(&["fetch", remote])
}

pub fn fetch_all() -> Result<(), String> {
    run(&["fetch", "--all", "--prune"])
}

/// The configured URL of every remote as `(name, url)`, exactly as written in
/// the config (before any `url.<base>.insteadOf` rewriting).
pub fn remote_urls() -> Result<Vec<(String, String)>, String> {
    // `--get-regexp` exits with 1 when nothing matches, i.e. no remotes.
    let output = run_output(&["config", "--get-regexp", r"^remote\..*\.url$"]).unwrap_or_default();
    Ok(output
        .lines()
        .filter_map(|line| {
            let (key, url) = line.split_once(' ')?;
            let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some((name.to_string(), url.trim().to_string()))
        })
        .collect())
}

/// The refs on `remote` matching `patterns` as `(commit, refname)`.
pub fn ls_remote(remote: &str, patterns: &[&str]) -> Result<Vec<(String, String)>, String> {
    let mut args = vec!["ls-remote", remote];
    args.extend_from_slice(patterns);
    Ok(run_output(&args)?
        .lines()
        .filter_map(|line| {
            let (commit, refname) = line.split_once('\t')?;
            Some((commit.to_string(), refname.to_string()))
        })
        .collect())
}

/// A branch on a remote, and the ref it is fetched into.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemoteBranch {
    pub remote: String,
    /// Its name on the remote, e.g. `main`.
    pub branch: String,
    /// Full name, e.g. `refs/remotes/origin/main`.
    pub tracking_ref: String,
}

impl RemoteBranch {
    /// The remote-tracking branch, e.g. `origin/main`.
    pub fn short_name(&self) -> &str {
        self.tracking_ref
            .strip_prefix("refs/remotes/")
            .unwrap_or(&self.tracking_ref)
    }
}

/// The upstream of every local branch that has one on a remote, whether or
/// not it was ever fetched.
pub fn list_remote_upstreams() -> Result<std::collections::HashMap<String, RemoteBranch>, String> {
    let output = run_output(&[
        "for-each-ref",
        "--format=%(refname)%09%(upstream)%09%(upstream:remotename)%09%(upstream:remoteref)",
        "refs/heads/",
    ])?;
    Ok(output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\t');
            let local = parts.next()?.strip_prefix("refs/heads/")?;
            let tracking_ref = parts.next().filter(|u| u.starts_with("refs/remotes/"))?;
            let remote = parts.next().filter(|r| !r.is_empty())?;
            let branch = parts.next()?.strip_prefix("refs/heads/")?;
            Some((
                local.to_string(),
                RemoteBranch {
                    remote: remote.to_string(),
                    branch: branch.to_string(),
                    tracking_ref: tracking_ref.to_string(),
                },
            ))
        })
        .collect())
}

/// Fetch only `branches` of `remote`, leaving its other remote-tracking
/// branches as they are. Returns the ones that exist there.
pub fn fetch_branches<'a>(
    remote: &str,
    branches: &[&'a RemoteBranch],
) -> Result<Vec<&'a RemoteBranch>, String> {
    let refs: Vec<String> = branches
        .iter()
        .map(|b| format!("refs/heads/{}", b.branch))
        .collect();
    let patterns: Vec<&str> = refs.iter().map(String::as_str).collect();
    let on_remote = ls_remote(remote, &patterns)?;
    let mut existing = Vec::new();
    let mut refspecs = Vec::new();
    for (branch, refname) in branches.iter().zip(&refs) {
        let Some((sha, _)) = on_remote.iter().find(|(_, name)| name == refname) else {
            continue;
        };
        existing.push(*branch);
        if super::refs::resolve_ref(&branch.tracking_ref)
            .ok()
            .as_deref()
            != Some(sha)
        {
            refspecs.push(format!("+{refname}:{}", branch.tracking_ref));
        }
    }
    if !refspecs.is_empty() {
        let mut args = vec!["fetch", remote];
        args.extend(refspecs.iter().map(String::as_str));
        run(&args)?;
    }
    Ok(existing)
}
