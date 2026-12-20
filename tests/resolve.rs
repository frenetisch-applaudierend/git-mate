//! `git mate update --resolve` and `git mate resolve`, with a fake agent
//! (see `common::FAKE_AGENT`).

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

fn git_output(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn tip(dir: &Path, rev: &str) -> String {
    git_output(dir, &["rev-parse", rev])
}

fn commit_file(dir: &Path, name: &str, content: &str) {
    std::fs::write(dir.join(name), content).unwrap();
    common::git(dir, &["add", name]);
    common::git(dir, &["commit", "-q", "-m", &format!("{name}: {content}")]);
}

fn commit_on(dir: &Path, branch: &str, name: &str, content: &str) {
    let current = git_output(dir, &["rev-parse", "--abbrev-ref", "HEAD"]);
    common::git(dir, &["checkout", "-q", branch]);
    commit_file(dir, name, content);
    common::git(dir, &["checkout", "-q", &current]);
}

fn file_at(dir: &Path, rev: &str, name: &str) -> String {
    git_output(dir, &["show", &format!("{rev}:{name}")])
}

/// Runs `git mate --json <args>` in `dir` with `FAKE_AGENT` set to `agent`,
/// expecting success, and returns `data`.
fn mate_json(dir: &Path, agent: &str, args: &[&str]) -> serde_json::Value {
    let output = common::git_mate()
        .arg("--json")
        .args(args)
        .current_dir(dir)
        .env("FAKE_AGENT", agent)
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let json = common::parse_single_json(&output);
    assert_eq!(json["ok"], true, "unexpected JSON: {json}");
    json["data"].clone()
}

/// Runs `git mate --json <args>` in `dir`, expecting failure with `code`, and
/// returns the error's `data`.
fn mate_error(dir: &Path, args: &[&str], code: &str) -> serde_json::Value {
    let output = common::git_mate()
        .arg("--json")
        .args(args)
        .current_dir(dir)
        .assert()
        .failure()
        .get_output()
        .stdout
        .clone();
    common::assert_json_error_code(&output, code)
}

fn entry<'a>(data: &'a serde_json::Value, branch: &str) -> &'a serde_json::Value {
    data["branches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["branch"] == branch)
        .unwrap_or_else(|| panic!("no entry for {branch}: {}", data["branches"]))
}

fn state_dir(dir: &Path, branch: &str) -> PathBuf {
    PathBuf::from(git_output(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    ))
    .join("mate/resolve")
    .join(branch.replace('/', "%2F"))
}

fn hidden_worktree(dir: &Path, branch: &str) -> PathBuf {
    state_dir(dir, branch).join("worktree")
}

/// `feature` and `main` both changed `file.txt` since `feature` branched
/// off; `feature` is checked out. An agent is installed.
struct Conflicting {
    repo: common::RepoWithoutRemote,
    _agent: tempfile::TempDir,
}

impl Conflicting {
    fn new() -> Self {
        let repo = common::RepoWithoutRemote::new();
        let dir = repo.path();
        commit_file(dir, "file.txt", "base");
        commit_file(dir, "other.txt", "other");
        common::git(dir, &["branch", "feature"]);
        commit_on(dir, "feature", "file.txt", "feature");
        commit_file(dir, "file.txt", "main");
        common::git(dir, &["checkout", "-q", "feature"]);
        let agent = common::install_fake_agent(dir);
        Self {
            repo,
            _agent: agent,
        }
    }

    fn dir(&self) -> &Path {
        self.repo.path()
    }

    /// `update --resolve` with `agent`, returning feature's outcome.
    fn update(&self, agent: &str, extra: &[&str]) -> serde_json::Value {
        let mut args = vec!["update", "--resolve"];
        args.extend_from_slice(extra);
        let data = mate_json(self.dir(), agent, &args);
        entry(&data, "feature").clone()
    }
}

// --- update --resolve ---

#[test]
fn resolve_keeps_the_result_for_review_and_the_branch_unchanged() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    let before = tip(dir, "feature");

    let feature = repo.update("", &[]);

    assert_eq!(feature["action"], "resolved", "{feature}");
    let resolution = &feature["resolution"];
    assert_eq!(resolution["status"], "pending", "{resolution}");
    assert_eq!(resolution["resolvedBy"], "agent");
    assert_eq!(resolution["provider"], "custom");
    assert_eq!(resolution["oldTip"], before.as_str());
    assert_eq!(resolution["warnings"], serde_json::json!([]));
    assert_eq!(resolution["failures"], serde_json::json!([]));
    assert_eq!(resolution["summary"], "Kept the branch's side of file.txt.");
    assert_eq!(feature["hint"], "git mate resolve show feature");
    assert_eq!(tip(dir, "feature"), before);
    assert_eq!(
        std::fs::read_to_string(dir.join("file.txt")).unwrap(),
        "feature"
    );

    let new_tip = resolution["newTip"].as_str().unwrap();
    assert_eq!(file_at(dir, new_tip, "file.txt"), "feature");
    assert_eq!(tip(dir, &format!("{new_tip}^")), tip(dir, "main"));
    let worktree = PathBuf::from(resolution["worktree"].as_str().unwrap());
    assert!(worktree.is_dir());
    assert_eq!(
        std::fs::canonicalize(&worktree).unwrap(),
        std::fs::canonicalize(hidden_worktree(dir, "feature")).unwrap()
    );
}

#[test]
fn conflict_without_resolve_is_still_skipped() {
    let repo = Conflicting::new();
    let dir = repo.dir();

    let data = mate_json(dir, "", &["update"]);

    let feature = entry(&data, "feature");
    assert_eq!(feature["action"], "skipped");
    assert!(feature.get("resolution").is_none());
    assert!(!state_dir(dir, "feature").exists());
}

#[test]
fn resolve_setting_turns_it_on_and_no_resolve_off() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    common::git(dir, &["config", "mate.update.resolve", "review"]);

    let data = mate_json(dir, "", &["update", "--no-resolve"]);
    assert_eq!(entry(&data, "feature")["action"], "skipped");

    let data = mate_json(dir, "", &["update"]);
    assert_eq!(entry(&data, "feature")["action"], "resolved");
}

#[test]
fn resolve_without_a_provider_fails_before_changing_anything() {
    let repo = common::RepoWithoutRemote::new();
    let dir = repo.path();
    commit_file(dir, "file.txt", "base");
    common::git(dir, &["branch", "feature"]);
    commit_on(dir, "feature", "file.txt", "feature");
    commit_file(dir, "file.txt", "main");
    common::git(dir, &["checkout", "-q", "feature"]);
    let before = tip(dir, "feature");

    let data = mate_error(dir, &["update", "--resolve"], "llm_not_configured");

    assert_eq!(data["setting"], "mate.llm.provider");
    assert_eq!(tip(dir, "feature"), before);
    assert!(!state_dir(dir, "feature").exists());
}

#[test]
fn dry_run_says_it_would_resolve_and_runs_no_agent() {
    let repo = Conflicting::new();
    let dir = repo.dir();

    let feature = repo.update("", &["--dry-run"]);

    assert_eq!(feature["action"], "would-resolve");
    assert!(!state_dir(dir, "feature").exists());
}

#[test]
fn branch_not_checked_out_is_resolved_and_accepted() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    common::git(dir, &["checkout", "-q", "main"]);

    let feature = repo.update("", &["feature"]);
    assert_eq!(feature["resolution"]["status"], "pending", "{feature}");
    let new_tip = feature["resolution"]["newTip"]
        .as_str()
        .unwrap()
        .to_string();

    let accepted = mate_json(dir, "", &["resolve", "accept", "feature"]);

    assert_eq!(accepted["newTip"], new_tip.as_str());
    assert_eq!(tip(dir, "feature"), new_tip);
    assert_eq!(
        std::fs::read_to_string(dir.join("file.txt")).unwrap(),
        "main"
    );
}

#[test]
fn merge_strategy_end_to_end() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    let old_tip = tip(dir, "feature");

    let feature = repo.update("", &["--merge"]);
    assert_eq!(feature["resolution"]["status"], "pending", "{feature}");
    assert_eq!(feature["resolution"]["strategy"], "merge");
    let commits = &feature["resolution"]["commits"];
    assert_eq!(statuses(&feature["resolution"]), ["resolved"], "{commits}");
    assert!(commits[0].get("original").is_none());
    assert_eq!(commits[0]["files"], serde_json::json!(["file.txt"]));

    mate_json(dir, "", &["resolve", "accept", "feature"]);

    assert_eq!(tip(dir, "feature^1"), old_tip);
    assert_eq!(tip(dir, "feature^2"), tip(dir, "main"));
    assert_eq!(
        git_output(dir, &["log", "-1", "--format=%s", "feature"]),
        "Merge branch 'main' into feature"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("file.txt")).unwrap(),
        "feature"
    );
}

#[test]
fn merge_from_a_remote_base_merges_the_commit_it_found_conflicting() {
    let remote = common::RepoWithRemote::new();
    let dir = remote.local_path();
    commit_file(dir, "file.txt", "base");
    common::git(dir, &["push", "-q", "origin", "main"]);
    common::git(dir, &["checkout", "-q", "-b", "feature"]);
    commit_file(dir, "file.txt", "feature");
    remote.push_file_commit_to_remote("file.txt", "remote", "remote change");
    remote.local_fetch();
    let _agent = common::install_fake_agent(dir);
    let origin_main = tip(dir, "origin/main");

    let data = mate_json(
        dir,
        "",
        &["update", "--resolve", "--merge", "--onto", "origin/main"],
    );
    assert_eq!(entry(&data, "feature")["resolution"]["status"], "pending");
    mate_json(dir, "", &["resolve", "accept", "feature"]);

    assert_eq!(tip(dir, "feature^2"), origin_main);
    assert_eq!(
        git_output(dir, &["log", "-1", "--format=%s", "feature"]),
        "Merge remote-tracking branch 'origin/main' into feature"
    );
}

// --- accept and reject ---

#[test]
fn accept_moves_the_branch_and_keeps_uncommitted_changes() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    std::fs::write(dir.join("other.txt"), "edited").unwrap();
    let feature = repo.update("", &[]);
    let new_tip = feature["resolution"]["newTip"]
        .as_str()
        .unwrap()
        .to_string();

    let accepted = mate_json(dir, "", &["resolve", "accept", "feature"]);

    assert_eq!(accepted["branch"], "feature");
    assert_eq!(accepted["stashKept"], false);
    assert_eq!(tip(dir, "feature"), new_tip);
    assert_eq!(tip(dir, "HEAD"), new_tip);
    assert_eq!(
        std::fs::read_to_string(dir.join("file.txt")).unwrap(),
        "feature"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("other.txt")).unwrap(),
        "edited"
    );
    assert_eq!(git_output(dir, &["stash", "list"]), "");
    assert!(!state_dir(dir, "feature").exists());
    assert!(!git_output(dir, &["worktree", "list"]).contains("mate/resolve"));
}

#[test]
fn accept_after_the_branch_moved_changes_nothing() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);
    commit_file(dir, "late.txt", "late");
    let moved = tip(dir, "feature");
    std::fs::write(dir.join("other.txt"), "edited").unwrap();

    let data = mate_error(dir, &["resolve", "accept", "feature"], "branch_moved");

    assert_eq!(data["stashKept"], false);
    assert_eq!(tip(dir, "feature"), moved);
    assert_eq!(
        std::fs::read_to_string(dir.join("other.txt")).unwrap(),
        "edited"
    );
    assert_eq!(git_output(dir, &["stash", "list"]), "");
    assert!(hidden_worktree(dir, "feature").is_dir());
}

#[test]
fn accept_while_the_branch_is_being_rebased_changes_nothing() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);
    let before = tip(dir, "feature");
    // A rebase by hand, which stops at the same conflict: finishing or
    // aborting it later would overwrite an accepted result.
    let status = Command::new("git")
        .args(["rebase", "main"])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(!status.status.success());

    let data = mate_error(
        dir,
        &["resolve", "accept", "feature"],
        "operation_in_progress",
    );

    assert_eq!(data["operation"], "rebase", "{data}");
    assert_eq!(tip(dir, "feature"), before);
    assert!(hidden_worktree(dir, "feature").is_dir());

    common::git(dir, &["rebase", "--abort"]);
    let accepted = mate_json(dir, "", &["resolve", "accept", "feature"]);
    assert_eq!(accepted["branch"], "feature");
    assert_ne!(tip(dir, "feature"), before);
}

#[test]
fn reject_removes_the_worktree_and_leaves_the_branch() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    let before = tip(dir, "feature");
    repo.update("", &[]);

    let rejected = mate_json(dir, "", &["resolve", "reject", "feature"]);

    assert_eq!(rejected["branch"], "feature");
    assert_eq!(tip(dir, "feature"), before);
    assert!(!state_dir(dir, "feature").exists());
    assert!(!git_output(dir, &["worktree", "list"]).contains("mate/resolve"));
}

#[test]
fn accept_and_reject_work_from_inside_the_hidden_worktree() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    let feature = repo.update("", &[]);
    let new_tip = feature["resolution"]["newTip"]
        .as_str()
        .unwrap()
        .to_string();

    let accepted = mate_json(&hidden_worktree(dir, "feature"), "", &["resolve", "accept"]);
    assert_eq!(accepted["branch"], "feature");
    assert_eq!(
        PathBuf::from(accepted["cd"].as_str().unwrap()),
        std::fs::canonicalize(dir).unwrap()
    );
    assert_eq!(tip(dir, "feature"), new_tip);

    commit_file(dir, "file.txt", "again");
    common::git(dir, &["checkout", "-q", "main"]);
    commit_file(dir, "file.txt", "main again");
    common::git(dir, &["checkout", "-q", "feature"]);
    repo.update("", &[]);
    let rejected = mate_json(&hidden_worktree(dir, "feature"), "", &["resolve", "reject"]);
    assert_eq!(rejected["branch"], "feature");
    assert!(!state_dir(dir, "feature").exists());
}

#[test]
fn manual_commit_in_the_hidden_worktree_is_what_lands() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);
    let hidden = hidden_worktree(dir, "feature");
    commit_file(&hidden, "manual.txt", "manual");
    let manual = tip(&hidden, "HEAD");

    let accepted = mate_json(dir, "", &["resolve", "accept", "feature"]);

    assert_eq!(accepted["newTip"], manual.as_str());
    assert_eq!(tip(dir, "feature"), manual);
}

#[test]
fn resolve_lists_resolutions() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);

    let data = mate_json(dir, "", &["resolve"]);

    let list = data["resolutions"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["branch"], "feature");
    assert_eq!(list[0]["status"], "pending");
}

#[test]
fn accept_without_a_resolution_fails() {
    let repo = Conflicting::new();
    let dir = repo.dir();

    mate_error(
        dir,
        &["resolve", "accept", "feature"],
        "no_pending_resolution",
    );
    mate_error(dir, &["resolve", "accept"], "no_pending_resolution");
}

// --- checks ---

#[test]
fn unfinished_operation_is_a_hard_failure_that_refuses_accept() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    let before = tip(dir, "feature");

    let feature = repo.update("leave", &[]);

    let resolution = &feature["resolution"];
    assert_eq!(resolution["status"], "failed", "{resolution}");
    let codes: Vec<&str> = resolution["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["code"].as_str().unwrap())
        .collect();
    assert!(codes.contains(&"operation-in-progress"), "{codes:?}");
    assert_eq!(feature["hint"], "git mate resolve show feature");

    let data = mate_error(dir, &["resolve", "accept", "feature"], "resolution_failed");
    assert!(!data["failures"].as_array().unwrap().is_empty());
    assert_eq!(tip(dir, "feature"), before);
}

#[test]
fn failed_resolution_fixed_by_hand_can_be_accepted() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("leave", &[]);
    let hidden = hidden_worktree(dir, "feature");
    std::fs::write(hidden.join("file.txt"), "by hand").unwrap();
    common::git(&hidden, &["add", "file.txt"]);
    let status = Command::new("git")
        .args(["rebase", "--continue"])
        .current_dir(&hidden)
        .env("GIT_EDITOR", "true")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .status()
        .unwrap();
    assert!(status.success());

    mate_json(dir, "", &["resolve", "accept", "feature"]);

    assert_eq!(file_at(dir, "feature", "file.txt"), "by hand");
}

fn warning_codes(resolution: &serde_json::Value) -> Vec<String> {
    resolution["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["code"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn agent_that_fails_or_writes_no_summary_is_warned_about() {
    let repo = Conflicting::new();

    let feature = repo.update("exit=3 no-summary", &[]);

    let resolution = &feature["resolution"];
    assert_eq!(resolution["status"], "pending", "{resolution}");
    assert_eq!(warning_codes(resolution), ["agent-failed", "no-summary"]);
}

#[test]
fn moving_another_branch_is_warned_about() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    common::git(dir, &["branch", "other", "main"]);

    let feature = repo.update("move-branch=other", &[]);

    let resolution = &feature["resolution"];
    assert_eq!(warning_codes(resolution), ["refs-changed"]);
    assert_eq!(resolution["refsChanged"][0]["ref"], "refs/heads/other");
}

#[test]
fn skipped_commit_is_reported_as_dropped() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    let original = tip(dir, "feature");

    let feature = repo.update("skip", &[]);

    let resolution = &feature["resolution"];
    assert_eq!(warning_codes(resolution), ["dropped"]);
    assert_eq!(
        resolution["warnings"][0]["commits"][0]["original"],
        original.as_str()
    );
    assert_eq!(statuses(resolution), ["dropped"]);
    assert_eq!(resolution["commits"][0]["original"], original.as_str());
}

#[test]
fn commit_already_in_the_base_is_not_dropped() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    commit_on(dir, "feature", "picked.txt", "picked");
    let picked = tip(dir, "feature");
    common::git(dir, &["checkout", "-q", "main"]);
    common::git(dir, &["cherry-pick", picked.as_str()]);
    common::git(dir, &["checkout", "-q", "feature"]);

    let feature = repo.update("", &[]);

    assert_eq!(
        feature["resolution"]["warnings"],
        serde_json::json!([]),
        "{feature}"
    );
    assert_eq!(statuses(&feature["resolution"]), ["resolved", "upstream"]);
}

#[test]
fn refs_that_move_after_the_run_are_not_reported() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);
    common::git(dir, &["branch", "later", "main"]);
    commit_on(dir, "main", "after.txt", "after");

    let data = mate_json(dir, "", &["resolve"]);

    let resolution = &data["resolutions"][0];
    assert_eq!(
        resolution["warnings"],
        serde_json::json!([]),
        "{resolution}"
    );
    assert!(resolution.get("refsChanged").is_none());
}

// --- resolve show and open ---

fn statuses(resolution: &serde_json::Value) -> Vec<String> {
    resolution["commits"]
        .as_array()
        .unwrap_or_else(|| panic!("no commits: {resolution}"))
        .iter()
        .map(|c| c["status"].as_str().unwrap().to_string())
        .collect()
}

/// [`Conflicting`], with a second, conflict-free commit on `feature`
/// (adding `clean.txt`) after the conflicting one. It is large enough that
/// appending a line keeps it recognizably the same change.
fn conflicting_then_clean() -> Conflicting {
    let repo = Conflicting::new();
    let dir = repo.dir();
    let lines: String = (1..=10).map(|n| format!("line {n}\n")).collect();
    std::fs::write(dir.join("clean.txt"), lines).unwrap();
    common::git(dir, &["add", "clean.txt"]);
    common::git(dir, &["commit", "-q", "-m", "Add clean.txt"]);
    repo
}

#[test]
fn show_classifies_each_commit_and_adds_patches() {
    let repo = conflicting_then_clean();
    let dir = repo.dir();
    let conflicting = tip(dir, "feature^");
    let clean = tip(dir, "feature");

    let feature = repo.update("add-commit", &[]);
    assert_eq!(
        statuses(&feature["resolution"]),
        ["resolved", "clean", "added"]
    );
    assert!(feature["resolution"]["commits"][0].get("patch").is_none());

    let shown = mate_json(dir, "", &["resolve", "show", "feature"]);
    let commits = shown["commits"].as_array().unwrap();
    assert_eq!(commits[0]["original"], conflicting.as_str());
    assert_eq!(commits[0]["files"], serde_json::json!(["file.txt"]));
    let patch = commits[0]["patch"].as_str().unwrap();
    assert!(patch.contains("-<<<<<<<"), "{patch}");
    assert!(patch.contains("+feature"), "{patch}");
    assert_eq!(commits[1]["original"], clean.as_str());
    assert!(commits[1].get("patch").is_none());
    assert!(commits[2].get("original").is_none());
    assert!(commits[2]["patch"].as_str().unwrap().contains("+agent"));
    assert_eq!(commits[2]["rewritten"], shown["newTip"]);
}

#[test]
fn commit_changed_without_a_conflict_is_modified() {
    let repo = conflicting_then_clean();

    let feature = repo.update("amend", &[]);

    let resolution = &feature["resolution"];
    assert_eq!(statuses(resolution), ["resolved", "modified"]);
    assert_eq!(
        resolution["commits"][1]["files"],
        serde_json::json!(["clean.txt"])
    );
    assert_eq!(resolution["warnings"], serde_json::json!([]));
}

#[test]
fn commit_changed_and_reworded_is_still_paired() {
    let repo = conflicting_then_clean();
    let clean = tip(repo.dir(), "feature");

    let feature = repo.update("amend reword", &[]);

    let resolution = &feature["resolution"];
    assert_eq!(
        statuses(resolution),
        ["resolved", "modified"],
        "{resolution}"
    );
    assert_eq!(resolution["commits"][1]["original"], clean.as_str());
    assert_eq!(resolution["commits"][1]["subject"], "Reworded by agent");
}

#[test]
fn reworded_commit_is_paired_by_its_patch() {
    let repo = conflicting_then_clean();
    let clean = tip(repo.dir(), "feature");

    let feature = repo.update("reword", &[]);

    let resolution = &feature["resolution"];
    assert_eq!(statuses(resolution), ["resolved", "clean"], "{resolution}");
    assert_eq!(resolution["commits"][1]["original"], clean.as_str());
}

#[test]
fn open_moves_the_shell_into_the_hidden_worktree() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);
    let proto = tempfile::NamedTempFile::new().unwrap();

    let output = common::git_mate()
        .args(["--json", "resolve", "open", "feature"])
        .current_dir(dir)
        .env("GIT_MATE_PROTO", proto.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let json = common::parse_single_json(&output);
    let worktree = hidden_worktree(dir, "feature");
    assert_eq!(json["data"]["cd"], worktree.to_str().unwrap());
    let messages = std::fs::read_to_string(proto.path()).unwrap();
    assert_eq!(messages.trim(), format!("CD:{}", worktree.display()));
}

#[test]
fn show_without_a_resolution_fails() {
    let repo = Conflicting::new();
    mate_error(
        repo.dir(),
        &["resolve", "show", "feature"],
        "no_pending_resolution",
    );
}

/// `feature` conflicts with `main`, which is pushed to a remote.
fn conflicting_with_remote() -> (common::RepoWithRemote, tempfile::TempDir) {
    let remote = common::RepoWithRemote::new();
    let dir = remote.local_path();
    commit_file(dir, "file.txt", "base");
    common::git(dir, &["branch", "feature"]);
    commit_on(dir, "feature", "file.txt", "feature");
    commit_file(dir, "file.txt", "main");
    common::git(dir, &["push", "-q", "origin", "main"]);
    common::git(dir, &["checkout", "-q", "feature"]);
    let agent = common::install_fake_agent(dir);
    (remote, agent)
}

#[test]
fn pushing_is_warned_about_but_fetching_is_not() {
    let (remote, _agent) = conflicting_with_remote();
    let dir = remote.local_path();

    let data = mate_json(dir, "fetch", &["update", "--resolve"]);
    assert_eq!(
        entry(&data, "feature")["resolution"]["warnings"],
        serde_json::json!([])
    );
    mate_json(dir, "", &["resolve", "reject", "feature"]);

    let data = mate_json(dir, "push=pushed", &["update", "--resolve"]);
    let resolution = &entry(&data, "feature")["resolution"];
    assert_eq!(warning_codes(resolution), ["refs-changed"]);
    assert_eq!(
        resolution["refsChanged"][0]["ref"],
        "refs/remotes/origin/pushed"
    );
}

// --- frozen branches ---

#[test]
fn pending_branch_is_skipped_by_update_and_refused_by_finish() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);
    let before = tip(dir, "feature");

    let feature = repo.update("", &[]);
    assert_eq!(feature["action"], "skipped");
    assert_eq!(feature["reason"], "its resolution is pending");

    let data = mate_error(dir, &["finish", "feature", "--force"], "resolution_pending");
    assert_eq!(data["branch"], "feature");
    assert_eq!(tip(dir, "feature"), before);
}

#[test]
fn stacked_branch_waits_for_review_of_its_parent() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    common::git(dir, &["branch", "child", "feature"]);
    commit_on(dir, "child", "child.txt", "child");
    let child_before = tip(dir, "child");

    let data = mate_json(dir, "", &["update", "--resolve", "feature", "child"]);

    assert_eq!(entry(&data, "feature")["action"], "resolved");
    let child = entry(&data, "child");
    assert_eq!(child["action"], "skipped");
    assert_eq!(child["reason"], "waiting for review of feature");
    assert_eq!(tip(dir, "child"), child_before);

    let accepted = mate_json(dir, "", &["resolve", "accept", "feature"]);
    assert_eq!(accepted["skippedChildren"], serde_json::json!(["child"]));
}

// --- update --resolve=auto ---

#[test]
fn auto_accepts_and_updates_the_whole_stack() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    common::git(dir, &["branch", "child", "feature"]);
    commit_on(dir, "child", "child.txt", "child");

    let data = mate_json(dir, "", &["update", "--resolve=auto", "feature", "child"]);

    let feature = entry(&data, "feature");
    assert_eq!(feature["action"], "rebased", "{feature}");
    assert!(feature.get("hint").is_none(), "{feature}");
    let resolution = &feature["resolution"];
    assert_eq!(resolution["status"], "accepted", "{resolution}");
    assert_eq!(resolution["accepted"], "auto");
    assert_eq!(resolution["newTip"], tip(dir, "feature").as_str());
    assert_eq!(tip(dir, "feature^"), tip(dir, "main"));
    assert_eq!(file_at(dir, "feature", "file.txt"), "feature");
    // feature is checked out: its worktree follows.
    assert_eq!(
        std::fs::read_to_string(dir.join("file.txt")).unwrap(),
        "feature"
    );
    assert!(!state_dir(dir, "feature").exists());

    let child = entry(&data, "child");
    assert_eq!(child["action"], "rebased", "{child}");
    assert_eq!(tip(dir, "child^"), tip(dir, "feature"));
}

#[test]
fn auto_setting_accepts() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    common::git(dir, &["config", "mate.update.resolve", "auto"]);

    let data = mate_json(dir, "", &["update"]);

    let feature = entry(&data, "feature");
    assert_eq!(feature["action"], "rebased", "{feature}");
    assert_eq!(feature["resolution"]["accepted"], "auto");
}

#[test]
fn auto_with_a_warning_stays_pending_and_the_stack_waits() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    common::git(dir, &["branch", "child", "feature"]);
    commit_on(dir, "child", "child.txt", "child");
    let before = tip(dir, "feature");
    let child_before = tip(dir, "child");

    let data = mate_json(
        dir,
        "exit=3",
        &["update", "--resolve=auto", "feature", "child"],
    );

    let feature = entry(&data, "feature");
    assert_eq!(feature["action"], "resolved", "{feature}");
    let resolution = &feature["resolution"];
    assert_eq!(resolution["status"], "pending", "{resolution}");
    assert!(resolution.get("accepted").is_none());
    assert_eq!(warning_codes(resolution), ["agent-failed"]);
    assert_eq!(feature["hint"], "git mate resolve show feature");
    assert_eq!(tip(dir, "feature"), before);
    assert!(hidden_worktree(dir, "feature").is_dir());

    let child = entry(&data, "child");
    assert_eq!(child["action"], "skipped");
    assert_eq!(child["reason"], "waiting for review of feature");
    assert_eq!(tip(dir, "child"), child_before);
}

#[test]
fn auto_with_a_dropped_commit_stays_pending() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    let before = tip(dir, "feature");

    let data = mate_json(dir, "skip", &["update", "--resolve=auto"]);
    let feature = entry(&data, "feature");

    assert_eq!(feature["action"], "resolved", "{feature}");
    assert_eq!(feature["resolution"]["status"], "pending");
    assert_eq!(tip(dir, "feature"), before);
}

#[test]
fn auto_accepts_when_a_commit_is_already_in_the_base() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    commit_on(dir, "feature", "picked.txt", "picked");
    let picked = tip(dir, "feature");
    common::git(dir, &["checkout", "-q", "main"]);
    common::git(dir, &["cherry-pick", picked.as_str()]);
    common::git(dir, &["checkout", "-q", "feature"]);

    let data = mate_json(dir, "", &["update", "--resolve=auto"]);
    let feature = entry(&data, "feature");

    assert_eq!(feature["action"], "rebased", "{feature}");
    let resolution = &feature["resolution"];
    assert_eq!(resolution["accepted"], "auto");
    assert_eq!(statuses(resolution), ["resolved", "upstream"]);
    assert_eq!(tip(dir, "feature^"), tip(dir, "main"));
}

#[test]
fn auto_dry_run_runs_no_agent_and_previews_the_stack() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    common::git(dir, &["branch", "child", "feature"]);
    commit_on(dir, "child", "child.txt", "child");
    let before = tip(dir, "feature");

    let data = mate_json(
        dir,
        "",
        &["update", "--resolve=auto", "--dry-run", "feature", "child"],
    );

    assert_eq!(entry(&data, "feature")["action"], "would-resolve");
    assert_eq!(entry(&data, "child")["action"], "rebased");
    assert_eq!(tip(dir, "feature"), before);
    assert!(!state_dir(dir, "feature").exists());
}

#[test]
fn hidden_worktree_is_left_out_of_overview_and_finish_all() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);

    let overview = mate_json(dir, "", &["overview"]);
    assert_eq!(overview["detached"], serde_json::json!([]));
    let feature = overview["branches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["branch"] == "feature")
        .unwrap();
    assert_eq!(feature["resolution"], "pending");

    let finished = mate_json(dir, "", &["finish", "--all", "--force"]);
    let skipped = finished["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1, "{finished}");
    assert_eq!(skipped[0]["code"], "resolution_pending");
    assert!(hidden_worktree(dir, "feature").is_dir());
    assert!(git_output(dir, &["worktree", "list"]).contains("mate/resolve"));
}

#[test]
fn sync_neither_moves_nor_deletes_a_pending_branch() {
    let (remote, _agent) = conflicting_with_remote();
    let dir = remote.local_path();
    common::git(dir, &["push", "-q", "-u", "origin", "feature"]);
    common::git(dir, &["branch", "child", "feature"]);
    commit_on(dir, "child", "child.txt", "child");
    common::git(dir, &["push", "-q", "-u", "origin", "child"]);
    mate_json(dir, "", &["update", "--resolve", "feature"]);
    remote.delete_remote_branch("feature");
    remote.delete_remote_branch("child");

    let data = mate_json(dir, "", &["sync", "--delete-pruned"]);

    let reasons: Vec<(String, String)> = data["branches"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["branch"] == "feature" || b["branch"] == "child")
        .map(|b| {
            (
                b["branch"].as_str().unwrap().to_string(),
                b["reason"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(reasons.len(), 2, "{data}");
    assert!(remote.local_branch_exists("feature"));
    assert!(remote.local_branch_exists("child"));
    assert!(
        reasons
            .iter()
            .any(|(b, r)| b == "child" && r == "waiting for review of feature"),
        "{reasons:?}"
    );
}

// --- interrupted runs ---

/// Rewrite the resolution's `state.json` as if its run were interrupted:
/// git-mate gone, and the agent `agent` (a pid) still running or gone.
fn interrupt(dir: &Path, branch: &str, agent: Option<u32>) {
    let path = state_dir(dir, branch).join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    state["status"] = "running".into();
    state["pid"] = 0x7fff_fff0u32.into();
    state["pidStartedAt"] = "Thu Jan  1 00:00:00 1970".into();
    match agent {
        Some(pid) => {
            let started = Command::new("ps")
                .args(["-o", "lstart=", "-p", &pid.to_string()])
                .output()
                .unwrap();
            state["agentPid"] = pid.into();
            state["agentStartedAt"] = String::from_utf8(started.stdout).unwrap().trim().into();
        }
        None => {
            state["agentPid"] = 0x7fff_fff1u32.into();
            state["agentStartedAt"] = "Thu Jan  1 00:00:00 1970".into();
        }
    }
    std::fs::write(&path, state.to_string()).unwrap();
}

#[test]
fn interrupted_run_is_failed_and_can_be_rejected() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);
    interrupt(dir, "feature", None);

    let data = mate_json(dir, "", &["resolve"]);
    assert_eq!(data["resolutions"][0]["status"], "failed");

    mate_json(dir, "", &["resolve", "reject", "feature"]);
    assert!(!state_dir(dir, "feature").exists());
}

#[test]
fn orphaned_agent_blocks_accept_and_is_stopped_by_reject() {
    let repo = Conflicting::new();
    let dir = repo.dir();
    repo.update("", &[]);
    let mut agent = Command::new("sleep").arg("60").spawn().unwrap();
    interrupt(dir, "feature", Some(agent.id()));

    let data = mate_json(dir, "", &["resolve"]);
    assert_eq!(data["resolutions"][0]["status"], "orphaned");
    mate_error(dir, &["resolve", "accept", "feature"], "resolution_running");

    let rejected = mate_json(dir, "", &["resolve", "reject", "feature"]);

    assert_eq!(rejected["stoppedAgent"], true);
    let status = agent.wait().unwrap();
    assert!(!status.success());
    assert!(!state_dir(dir, "feature").exists());
}
