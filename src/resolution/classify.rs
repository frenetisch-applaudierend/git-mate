//! What became of each of the branch's commits: pair the original commits
//! with the ones in the result, and tell how far each result differs from
//! what git would have made of it on its own (its resolution diff).

use std::collections::{HashMap, HashSet};
use std::io::Write as _;

use crate::git::git_output;
use crate::llm::Operation;

use super::state::State;

/// The tree of an empty commit, the parent of a root commit's changes.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CommitStatus {
    /// Exactly what git makes of the original on the new base.
    Clean,
    /// It conflicted, and the conflict was resolved.
    Resolved,
    /// It did not conflict, but differs from what git makes of it.
    Modified,
    /// New in the result.
    Added,
    /// Missing from the result, and its changes are not in the base.
    Dropped,
    /// Missing from the result because the base already has its changes.
    Upstream,
}

impl CommitStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Resolved => "resolved",
            Self::Modified => "modified",
            Self::Added => "added",
            Self::Dropped => "dropped",
            Self::Upstream => "upstream",
        }
    }
}

/// One row of the commit table.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    /// The commit on the branch, if it had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original: Option<String>,
    /// The commit in the result, if it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewritten: Option<String>,
    pub subject: String,
    pub status: CommitStatus,
    /// Conflicted or changed files, for `resolved` and `modified`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// The diff that shows what to review: the resolution diff, or the
    /// whole change of an added or dropped commit. Only on request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
    /// The two trees `patch` compares.
    #[serde(skip)]
    diff: Option<(String, String)>,
}

impl Commit {
    /// Whether a reviewer needs to look at it.
    pub fn needs_review(&self) -> bool {
        !matches!(self.status, CommitStatus::Clean | CommitStatus::Upstream)
    }

    /// Its patch, colored for a terminal or plain.
    pub fn patch(&self, color: bool) -> Result<Option<String>, String> {
        let Some((from, to)) = &self.diff else {
            return Ok(None);
        };
        let color = if color {
            "--color=always"
        } else {
            "--no-color"
        };
        git_output(&["diff", color, "--no-ext-diff", from, to]).map(Some)
    }

    fn new(
        original: Option<&str>,
        rewritten: Option<&str>,
        subject: String,
        status: CommitStatus,
    ) -> Self {
        Self {
            original: original.map(str::to_string),
            rewritten: rewritten.map(str::to_string),
            subject,
            status,
            files: Vec::new(),
            patch: None,
            diff: None,
        }
    }
}

/// Classify the commits of `state`'s resolution, whose result is at `head`.
pub fn classify(state: &State, head: &str) -> Result<Vec<Commit>, String> {
    let new = match state.strategy {
        // The branch's own commits stay as they are under the merge; what
        // to review is the merge and whatever came after it.
        Operation::Merge => commits(&[head, &not(&state.base.tip), &not(&state.old_tip)])?,
        Operation::Rebase => commits(&[head, &not(&state.base.tip)])?,
    };
    let original = match state.strategy {
        Operation::Merge => Vec::new(),
        Operation::Rebase => commits(&[&state.old_tip, &not(&state.base.boundary)])?
            .into_iter()
            .filter(|c| !c.is_merge())
            .collect(),
    };

    let pairs = pair(&original, &new, state, head)?;
    let paired_new: HashMap<&str, &str> = pairs
        .iter()
        .map(|(o, n)| (n.as_str(), o.as_str()))
        .collect();
    let by_sha: HashMap<&str, &Info> = original.iter().map(|c| (c.sha.as_str(), c)).collect();

    let mut table = Vec::new();
    for commit in &new {
        let row = if commit.is_merge() {
            remerge(commit)?
        } else if let Some(original) = paired_new.get(commit.sha.as_str()) {
            rebased(by_sha[original], commit)?
        } else {
            let mut row = Commit::new(
                None,
                Some(&commit.sha),
                commit.subject.clone(),
                CommitStatus::Added,
            );
            row.diff = Some((commit.parent_tree(), commit.sha.clone()));
            row
        };
        table.push(row);
    }

    let paired_original: HashSet<&str> = pairs.iter().map(|(o, _)| o.as_str()).collect();
    let missing: Vec<&Info> = original
        .iter()
        .filter(|c| !paired_original.contains(c.sha.as_str()))
        .collect();
    if !missing.is_empty() {
        let upstream = in_base(state)?;
        for commit in missing {
            let mut row = Commit::new(
                Some(&commit.sha),
                None,
                commit.subject.clone(),
                if upstream.contains(&commit.sha) {
                    CommitStatus::Upstream
                } else {
                    CommitStatus::Dropped
                },
            );
            if row.status == CommitStatus::Dropped {
                row.diff = Some((commit.parent_tree(), commit.sha.clone()));
            }
            table.push(row);
        }
    }
    Ok(table)
}

/// Fill in the patch of every commit that needs a review.
pub fn add_patches(commits: &mut [Commit]) -> Result<(), String> {
    for commit in commits.iter_mut().filter(|c| c.needs_review()) {
        commit.patch = commit.patch(false)?;
    }
    Ok(())
}

/// A commit as `git log` lists it.
struct Info {
    sha: String,
    parents: Vec<String>,
    subject: String,
}

impl Info {
    fn is_merge(&self) -> bool {
        self.parents.len() > 1
    }

    /// What its changes apply to: its first parent, or nothing.
    fn parent_tree(&self) -> String {
        self.parents
            .first()
            .cloned()
            .unwrap_or_else(|| EMPTY_TREE.to_string())
    }
}

fn not(rev: &str) -> String {
    format!("^{rev}")
}

/// The commits `revs` selects, oldest first.
fn commits(revs: &[&str]) -> Result<Vec<Info>, String> {
    let mut args = vec!["log", "--reverse", "--format=%H%x00%P%x00%s"];
    args.extend_from_slice(revs);
    args.push("--");
    let log = git_output(&args)?;
    Ok(log
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\0');
            Some(Info {
                sha: fields.next()?.to_string(),
                parents: fields
                    .next()?
                    .split_whitespace()
                    .map(str::to_string)
                    .collect(),
                subject: fields.next().unwrap_or_default().to_string(),
            })
        })
        .collect())
}

/// Pair each original commit with the result's commit it became: same
/// patch, else same subject, else whatever `git range-diff` pairs it with.
fn pair(
    original: &[Info],
    new: &[Info],
    state: &State,
    head: &str,
) -> Result<Vec<(String, String)>, String> {
    let new: Vec<&Info> = new.iter().filter(|c| !c.is_merge()).collect();
    if original.is_empty() || new.is_empty() {
        return Ok(Vec::new());
    }
    let mut pairs = Vec::new();
    let mut taken_original = HashSet::new();
    let mut taken_new = HashSet::new();
    let mut take = |o: &str, n: &str, pairs: &mut Vec<(String, String)>| {
        if taken_original.insert(o.to_string()) && taken_new.insert(n.to_string()) {
            pairs.push((o.to_string(), n.to_string()));
        }
    };

    let original_ids = patch_ids(&format!("{}..{}", state.base.boundary, state.old_tip))?;
    let new_ids = patch_ids(&format!("{}..{head}", state.base.tip))?;
    let mut by_id: HashMap<&str, Vec<&str>> = HashMap::new();
    for commit in &new {
        if let Some(id) = new_ids.get(&commit.sha) {
            by_id.entry(id).or_default().push(&commit.sha);
        }
    }
    for commit in original {
        let Some(id) = original_ids.get(&commit.sha) else {
            continue;
        };
        if let Some(candidates) = by_id.get_mut(id.as_str())
            && !candidates.is_empty()
        {
            let n = candidates.remove(0);
            take(&commit.sha, n, &mut pairs);
        }
    }

    for commit in original {
        if pairs.iter().any(|(o, _)| o == &commit.sha) {
            continue;
        }
        if let Some(n) = new
            .iter()
            .find(|n| n.subject == commit.subject && !pairs.iter().any(|(_, p)| p == &n.sha))
        {
            take(&commit.sha, &n.sha, &mut pairs);
        }
    }

    let left = original.len() - pairs.len();
    let right = new.len() - pairs.len();
    if left > 0 && right > 0 {
        for (o, n) in range_diff_pairs(original, &new, state, head)? {
            if !pairs.iter().any(|(po, pn)| *po == o || *pn == n) {
                take(&o, &n, &mut pairs);
            }
        }
    }
    Ok(pairs)
}

/// The stable patch-id of each commit in `range` that has changes.
fn patch_ids(range: &str) -> Result<HashMap<String, String>, String> {
    let log = std::process::Command::new("git")
        .args([
            "log",
            "-p",
            "--no-merges",
            "--no-color",
            "--no-ext-diff",
            "--format=commit %H",
            range,
            "--",
        ])
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !log.status.success() {
        return Err(format!("`git log -p {range}` failed"));
    }
    let mut child = std::process::Command::new("git")
        .args(["patch-id", "--stable"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to run git: {e}"))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let input = log.stdout;
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let output = child
        .wait_with_output()
        .map_err(|e| format!("`git patch-id` failed: {e}"))?;
    let _ = writer.join();
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(id, sha)| (sha.to_string(), id.to_string()))
        .collect())
}

/// The pairs `git range-diff` finds between the original commits and the
/// result's, for those it shows as the same (`=`) or changed (`!`).
fn range_diff_pairs(
    original: &[Info],
    new: &[&Info],
    state: &State,
    head: &str,
) -> Result<Vec<(String, String)>, String> {
    let output = git_output(&[
        "range-diff",
        "--no-color",
        "--no-patch",
        &format!("{}..{}", state.base.boundary, state.old_tip),
        &format!("{}..{head}", state.base.tip),
    ])?;
    fn full<'a>(short: &str, mut among: impl Iterator<Item = &'a str>) -> Option<String> {
        among.find(|sha| sha.starts_with(short)).map(str::to_string)
    }
    Ok(output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [_, left, marker, _, right, ..] = fields.as_slice() else {
                return None;
            };
            if !matches!(*marker, "=" | "!") {
                return None;
            }
            let o = full(left, original.iter().map(|c| c.sha.as_str()))?;
            let n = full(right, new.iter().map(|c| c.sha.as_str()))?;
            Some((o, n))
        })
        .collect())
}

/// The original commits whose changes the base already has.
fn in_base(state: &State) -> Result<HashSet<String>, String> {
    let cherry = git_output(&[
        "cherry",
        &state.base.tip,
        &state.old_tip,
        &state.base.boundary,
    ])?;
    Ok(cherry
        .lines()
        .filter_map(|line| line.strip_prefix("- "))
        .map(str::to_string)
        .collect())
}

/// `original` became `new`: compare `new` with what git makes of
/// `original` on `new`'s parent.
fn rebased(original: &Info, new: &Info) -> Result<Commit, String> {
    let auto = merge_tree(&[
        &format!("--merge-base={}", original.parent_tree()),
        &new.parent_tree(),
        &original.sha,
    ])?;
    Ok(row(Some(&original.sha), new, auto))
}

/// A merge in the result: compare it with what git makes of merging its
/// parents (`git show --remerge-diff`).
fn remerge(merge: &Info) -> Result<Commit, String> {
    let auto = merge_tree(&[&merge.parents[0], &merge.parents[1]])?;
    Ok(row(None, merge, auto))
}

fn row(original: Option<&str>, new: &Info, auto: MergeTree) -> Commit {
    let changed = git_output(&["diff", "--name-only", "--no-renames", &auto.tree, &new.sha])
        .map(|out| out.lines().map(str::to_string).collect::<Vec<_>>())
        .unwrap_or_default();
    let status = if !auto.conflicts.is_empty() {
        CommitStatus::Resolved
    } else if changed.is_empty() {
        CommitStatus::Clean
    } else {
        CommitStatus::Modified
    };
    let mut files = auto.conflicts;
    files.extend(changed);
    files.sort();
    files.dedup();
    let mut row = Commit::new(original, Some(&new.sha), new.subject.clone(), status);
    if status != CommitStatus::Clean {
        row.files = files;
    }
    row.diff = Some((auto.tree, new.sha.clone()));
    row
}

/// What `git merge-tree --write-tree` made: a tree (with conflict markers
/// in the files that conflicted) and the files that did.
struct MergeTree {
    tree: String,
    conflicts: Vec<String>,
}

fn merge_tree(args: &[&str]) -> Result<MergeTree, String> {
    let mut all = vec!["merge-tree", "--write-tree", "--name-only", "--no-messages"];
    all.extend_from_slice(args);
    let output = std::process::Command::new("git")
        .args(&all)
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    // 0: merged cleanly, 1: with conflicts; anything else is an error.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(format!(
            "`git {}` failed: {}",
            all.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let tree = lines.next().unwrap_or_default().to_string();
    let conflicts = lines
        .take_while(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    Ok(MergeTree { tree, conflicts })
}
