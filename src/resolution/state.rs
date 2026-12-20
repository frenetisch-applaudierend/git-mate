//! Where a resolution lives (`.git/mate/resolve/<branch>/`), its
//! `state.json`, and whether the processes behind a running one are alive.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::llm::Operation;

const VERSION: u32 = 1;

/// What `state.json` records. The commit table, hard failures and dropped
/// commits are never stored: they are recomputed from the worktree, so
/// manual changes there are always reflected.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub version: u32,
    pub branch: String,
    pub strategy: Operation,
    pub base: BaseSnapshot,
    /// Where the branch was when the resolution started; accept only moves
    /// it if it is still there.
    pub old_tip: String,
    pub provider: String,
    pub status: StoredStatus,
    pub resolved_by: ResolvedBy,
    /// The git-mate process that runs the agent, and when it started (as
    /// `ps` reports it, to tell a reused pid apart).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_started_at: Option<String>,
    /// Unix seconds.
    pub started_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_exit_code: Option<i32>,
    /// The watched refs when the agent started; kept only for debugging.
    #[serde(default)]
    pub refs_before: BTreeMap<String, String>,
    /// Watched refs that moved while the agent ran, computed once when it
    /// exited.
    #[serde(default)]
    pub refs_changed: Vec<RefChange>,
}

/// The base as it was when the resolution started.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaseSnapshot {
    /// As the user knows it, e.g. `main` or `origin/main`.
    pub branch: String,
    pub tip: String,
    /// Commits after this one are the branch's own (rebase only).
    pub boundary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefChange {
    #[serde(rename = "ref")]
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// The status as written to `state.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoredStatus {
    Running,
    Pending,
    Failed,
}

/// The status as it is now: a stored `running` is checked against the
/// processes it names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// git-mate is still running the agent.
    Running,
    /// git-mate is gone, but the agent is still running.
    Orphaned,
    Pending,
    Failed,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Running => "running",
            Status::Orphaned => "orphaned",
            Status::Pending => "pending",
            Status::Failed => "failed",
        }
    }

    /// An agent is still at work: accepting or rejecting would pull the
    /// worktree out from under it.
    pub fn agent_alive(self) -> bool {
        matches!(self, Status::Running | Status::Orphaned)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ResolvedBy {
    Agent,
    /// The operation went through in the hidden worktree without stopping,
    /// so no agent ran.
    Git,
}

impl State {
    pub fn new(
        branch: &str,
        strategy: Operation,
        base: BaseSnapshot,
        old_tip: &str,
        provider: &str,
        resolved_by: ResolvedBy,
    ) -> Self {
        Self {
            version: VERSION,
            branch: branch.to_string(),
            strategy,
            base,
            old_tip: old_tip.to_string(),
            provider: provider.to_string(),
            status: StoredStatus::Running,
            resolved_by,
            pid: None,
            pid_started_at: None,
            agent_pid: None,
            agent_started_at: None,
            started_at: unix_now(),
            duration_ms: None,
            agent_exit_code: None,
            refs_before: BTreeMap::new(),
            refs_changed: Vec::new(),
        }
    }

    pub fn status(&self) -> Status {
        match self.status {
            StoredStatus::Pending => Status::Pending,
            StoredStatus::Failed => Status::Failed,
            StoredStatus::Running => {
                if is_alive(self.pid, self.pid_started_at.as_deref()) {
                    Status::Running
                } else if is_alive(self.agent_pid, self.agent_started_at.as_deref()) {
                    Status::Orphaned
                } else {
                    // Interrupted (Ctrl-C reaches the agent too) or crashed.
                    Status::Failed
                }
            }
        }
    }

    pub fn paths(&self) -> Result<Paths, String> {
        Paths::of(&self.branch)
    }

    /// Write `state.json`, replacing it in one step.
    pub fn save(&self) -> Result<(), String> {
        let paths = self.paths()?;
        let json = serde_json::to_string_pretty(self).expect("state is always serializable");
        let tmp = paths.dir.join("state.json.tmp");
        std::fs::write(&tmp, json + "\n")
            .and_then(|()| std::fs::rename(&tmp, &paths.state))
            .map_err(|e| format!("failed to write {}: {e}", paths.state.display()))
    }
}

/// The files of one branch's resolution.
pub struct Paths {
    pub dir: PathBuf,
    pub state: PathBuf,
    pub summary: PathBuf,
    pub log: PathBuf,
    pub worktree: PathBuf,
}

impl Paths {
    pub fn of(branch: &str) -> Result<Self, String> {
        Ok(Self::in_dir(root()?.join(encode(branch))))
    }

    fn in_dir(dir: PathBuf) -> Self {
        Self {
            state: dir.join("state.json"),
            summary: dir.join("summary.txt"),
            log: dir.join("agent.log"),
            worktree: dir.join("worktree"),
            dir,
        }
    }
}

/// `.git/mate/resolve`, with symlinks resolved when it exists.
pub fn root() -> Result<PathBuf, String> {
    let root = crate::git::git_common_dir()?.join("mate").join("resolve");
    Ok(std::fs::canonicalize(&root).unwrap_or(root))
}

/// The resolution of `branch`, if it has one.
pub fn load(branch: &str) -> Result<Option<State>, String> {
    read(&Paths::of(branch)?.state)
}

fn read(path: &Path) -> Result<Option<State>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("failed to read {}: {e}", path.display())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| format!("failed to parse {}: {e}", path.display()))
}

/// Every resolution, by branch name.
pub fn list() -> Result<Vec<State>, String> {
    let root = root()?;
    let entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("failed to read {}: {e}", root.display())),
    };
    let mut states = Vec::new();
    for entry in entries.flatten() {
        if let Some(state) = read(&Paths::in_dir(entry.path()).state)? {
            states.push(state);
        }
    }
    states.sort_by(|a, b| a.branch.cmp(&b.branch));
    Ok(states)
}

/// The resolution that freezes `branch`, if any. While it exists, whatever
/// its status, no command may rewrite, reset or delete the branch, nor
/// update the branches stacked on it.
pub fn blocking(branch: &str) -> Result<Option<State>, String> {
    load(branch)
}

/// The resolution whose hidden worktree contains `dir`.
pub fn containing(dir: &Path) -> Result<Option<State>, String> {
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    Ok(list()?.into_iter().find(|state| {
        state.paths().is_ok_and(|paths| {
            let worktree = std::fs::canonicalize(&paths.worktree).unwrap_or(paths.worktree);
            dir.starts_with(worktree)
        })
    }))
}

/// `branch` as one path component: `/` and `%` are escaped.
fn encode(branch: &str) -> String {
    branch.replace('%', "%25").replace('/', "%2F")
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// When process `pid` started, as `ps` reports it; `None` if there is no
/// such process, or it has exited and only waits to be reaped (a zombie).
pub fn process_started_at(pid: u32) -> Option<String> {
    let output = std::process::Command::new("ps")
        .args(["-o", "stat=,lstart=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&output.stdout);
    let (stat, started) = line.trim().split_once(char::is_whitespace)?;
    let started = started.trim();
    (!stat.starts_with('Z') && !started.is_empty()).then(|| started.to_string())
}

/// Whether `pid` is still the process that started at `started_at`.
fn is_alive(pid: Option<u32>, started_at: Option<&str>) -> bool {
    match (pid, started_at) {
        (Some(pid), Some(started_at)) => process_started_at(pid).as_deref() == Some(started_at),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_keeps_branch_names_one_component() {
        assert_eq!(encode("feature-x"), "feature-x");
        assert_eq!(encode("feature/hdl/x"), "feature%2Fhdl%2Fx");
        assert_eq!(encode("50%/off"), "50%25%2Foff");
    }

    #[cfg(unix)]
    #[test]
    fn this_process_is_alive_and_a_changed_start_time_is_not() {
        let pid = std::process::id();
        let started = process_started_at(pid).expect("ps knows this process");
        assert!(is_alive(Some(pid), Some(&started)));
        assert!(!is_alive(Some(pid), Some("Thu Jan  1 00:00:00 1970")));
        assert!(!is_alive(None, Some(&started)));
    }
}
