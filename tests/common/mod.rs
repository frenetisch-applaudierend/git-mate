#![allow(dead_code)]

use std::process::Command;
use tempfile::TempDir;

pub fn git_mate() -> assert_cmd::Command {
    let mut cmd = assert_cmd::Command::new(assert_cmd::cargo::cargo_bin!("git-mate"));
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
    cmd
}

/// A `git` command with the developer's global/system config neutralized.
///
/// Tests spawn the real `git-mate` binary, which reads its settings
/// (`mate.worktreeroot`, `mate.defaultbranchmode`, ...) from git config —
/// including the host's `~/.gitconfig`. Point `GIT_CONFIG_GLOBAL` and
/// `GIT_CONFIG_SYSTEM` at `/dev/null` so ambient config never leaks into a
/// test run; git-mate and every git subprocess it spawns inherit these.
fn git_cmd() -> Command {
    let mut cmd = Command::new("git");
    isolate_git_config(&mut cmd);
    cmd
}

fn isolate_git_config(cmd: &mut Command) {
    cmd.env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null");
}

/// Create a temporary protocol file and return a guard (keeps the file alive) and its path.
/// Pass the path as `GIT_MATE_PROTO` to activate shell integration.
pub fn proto_file() -> (tempfile::NamedTempFile, std::path::PathBuf) {
    let f = tempfile::NamedTempFile::new().unwrap();
    let path = f.path().to_path_buf();
    (f, path)
}

pub struct RepoWithoutRemote {
    pub dir: TempDir,
}

impl RepoWithoutRemote {
    /// Init a repo with one empty commit on `main`.
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let p = dir.path();
        // Use symbolic-ref instead of `init -b` for broader git compatibility.
        git_silent(p, &["init"]);
        git_silent(p, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        git_silent(p, &["config", "user.email", "test@test.com"]);
        git_silent(p, &["config", "user.name", "Test"]);
        git_silent(p, &["commit", "--allow-empty", "-m", "init"]);
        Self { dir }
    }

    pub fn path(&self) -> &std::path::Path {
        self.dir.path()
    }

    pub fn git(&self, args: &[&str]) {
        git(self.path(), args);
    }

    pub fn current_branch(&self) -> String {
        rev_parse_output(self.path(), &["rev-parse", "--abbrev-ref", "HEAD"])
    }

    pub fn head_commit(&self) -> String {
        rev_parse_output(self.path(), &["rev-parse", "HEAD"])
    }

    pub fn branch_exists(&self, branch: &str) -> bool {
        git_cmd()
            .args(["rev-parse", "--verify", branch])
            .current_dir(self.path())
            .output()
            .unwrap()
            .status
            .success()
    }
}

/// A bare remote repo paired with a local clone — no network needed.
pub struct RepoWithRemote {
    bare: TempDir,
    pub local: TempDir,
}

impl RepoWithRemote {
    pub fn new() -> Self {
        Self::with_default_branch("main")
    }

    /// Create a bare remote whose HEAD points to `branch`, then clone it locally.
    pub fn with_default_branch(branch: &str) -> Self {
        let bare = TempDir::new().unwrap();

        // Init bare and point HEAD at the desired branch.
        git_silent(bare.path(), &["init", "--bare"]);
        git_silent(
            bare.path(),
            &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
        );

        // Scratch clone: init, set HEAD, commit, push to bare.
        let scratch = TempDir::new().unwrap();
        let bare_url = bare.path().to_str().unwrap().to_string();
        git_silent(scratch.path(), &["init"]);
        git_silent(
            scratch.path(),
            &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
        );
        git_silent(scratch.path(), &["config", "user.email", "test@test.com"]);
        git_silent(scratch.path(), &["config", "user.name", "Test"]);
        git_silent(scratch.path(), &["remote", "add", "origin", &bare_url]);
        git_silent(scratch.path(), &["commit", "--allow-empty", "-m", "init"]);
        git_silent(scratch.path(), &["push", "-u", "origin", branch]);

        // Clone bare into local.
        let local = TempDir::new().unwrap();
        git_silent(local.path(), &["clone", &bare_url, "."]);
        git_silent(local.path(), &["config", "user.email", "test@test.com"]);
        git_silent(local.path(), &["config", "user.name", "Test"]);

        RepoWithRemote { bare, local }
    }

    pub fn local_path(&self) -> &std::path::Path {
        self.local.path()
    }

    pub fn bare_path(&self) -> &std::path::Path {
        self.bare.path()
    }

    pub fn local_current_branch(&self) -> String {
        rev_parse_output(self.local_path(), &["rev-parse", "--abbrev-ref", "HEAD"])
    }

    pub fn local_head_commit(&self) -> String {
        rev_parse_output(self.local_path(), &["rev-parse", "HEAD"])
    }

    pub fn branch_tip(&self, branch: &str) -> String {
        rev_parse_output(self.local_path(), &["rev-parse", branch])
    }

    pub fn local_git(&self, args: &[&str]) {
        git(self.local_path(), args);
    }

    pub fn remote_tracking_exists(&self, tracking_ref: &str) -> bool {
        git_cmd()
            .args(["rev-parse", "--verify", tracking_ref])
            .current_dir(self.local_path())
            .output()
            .unwrap()
            .status
            .success()
    }

    /// Push a new empty commit onto the remote's current branch.
    pub fn push_commit_to_remote(&self, message: &str) {
        let scratch = TempDir::new().unwrap();
        let bare_url = self.bare_path().to_str().unwrap().to_string();
        git_silent(scratch.path(), &["clone", &bare_url, "."]);
        git_silent(scratch.path(), &["config", "user.email", "test@test.com"]);
        git_silent(scratch.path(), &["config", "user.name", "Test"]);
        git_silent(scratch.path(), &["commit", "--allow-empty", "-m", message]);
        git_silent(scratch.path(), &["push"]);
    }

    /// Push a new empty commit onto a specific remote branch.
    pub fn push_commit_to_remote_branch(&self, branch: &str, message: &str) {
        let scratch = TempDir::new().unwrap();
        let bare_url = self.bare_path().to_str().unwrap().to_string();
        git_silent(scratch.path(), &["clone", &bare_url, "."]);
        git_silent(scratch.path(), &["config", "user.email", "test@test.com"]);
        git_silent(scratch.path(), &["config", "user.name", "Test"]);
        git_silent(scratch.path(), &["checkout", branch]);
        git_silent(scratch.path(), &["commit", "--allow-empty", "-m", message]);
        git_silent(scratch.path(), &["push"]);
    }

    /// Create a new branch on the remote via a scratch clone.
    pub fn push_branch_to_remote(&self, branch: &str) {
        let scratch = TempDir::new().unwrap();
        let bare_url = self.bare_path().to_str().unwrap().to_string();
        git_silent(scratch.path(), &["clone", &bare_url, "."]);
        git_silent(scratch.path(), &["config", "user.email", "test@test.com"]);
        git_silent(scratch.path(), &["config", "user.name", "Test"]);
        git_silent(scratch.path(), &["checkout", "-b", branch]);
        git_silent(
            scratch.path(),
            &["commit", "--allow-empty", "-m", &format!("add {branch}")],
        );
        git_silent(scratch.path(), &["push", "origin", branch]);
    }

    /// Delete a branch directly from the bare repo.
    pub fn delete_remote_branch(&self, branch: &str) {
        git_silent(self.bare_path(), &["branch", "-D", branch]);
    }

    /// Fetch from remote so the tracking ref exists locally.
    pub fn local_fetch(&self) {
        git_silent(self.local_path(), &["fetch", "--prune"]);
    }

    /// Create a local branch tracking origin/<branch> (must already be fetched).
    /// Leaves the repo on its original branch.
    pub fn create_local_tracking_branch(&self, branch: &str) {
        let current = self.local_current_branch();
        git_silent(
            self.local_path(),
            &["checkout", "-b", branch, &format!("origin/{branch}")],
        );
        git_silent(self.local_path(), &["checkout", &current]);
    }

    pub fn local_branch_exists(&self, branch: &str) -> bool {
        git_cmd()
            .args(["rev-parse", "--verify", &format!("refs/heads/{branch}")])
            .current_dir(self.local_path())
            .output()
            .unwrap()
            .status
            .success()
    }

    /// Push a commit that writes a real file to the remote's default branch.
    /// Unlike push_commit_to_remote, this actually changes the tree so a
    /// fast-forward that only moves the ref (without updating the index) will
    /// be detectable via `git status`.
    pub fn push_file_commit_to_remote(&self, filename: &str, content: &str, message: &str) {
        let scratch = TempDir::new().unwrap();
        let bare_url = self.bare_path().to_str().unwrap().to_string();
        git_silent(scratch.path(), &["clone", &bare_url, "."]);
        git_silent(scratch.path(), &["config", "user.email", "test@test.com"]);
        git_silent(scratch.path(), &["config", "user.name", "Test"]);
        std::fs::write(scratch.path().join(filename), content).unwrap();
        git_silent(scratch.path(), &["add", filename]);
        git_silent(scratch.path(), &["commit", "-m", message]);
        git_silent(scratch.path(), &["push"]);
    }

    /// Make a local commit on <branch> that has NOT been pushed.
    pub fn make_local_commit_on(&self, branch: &str, message: &str) {
        let current = self.local_current_branch();
        git_silent(self.local_path(), &["checkout", branch]);
        git_silent(
            self.local_path(),
            &["commit", "--allow-empty", "-m", message],
        );
        git_silent(self.local_path(), &["checkout", &current]);
    }
}

pub fn git(dir: &std::path::Path, args: &[&str]) {
    let s = git_cmd().args(args).current_dir(dir).status().unwrap();
    assert!(s.success(), "git {:?} failed in {:?}", args, dir);
}

/// Run git as if at `unix_time`, which is what its reflog entries record.
pub fn git_at(dir: &std::path::Path, unix_time: u64, args: &[&str]) {
    let date = format!("{unix_time} +0000");
    let s = git_cmd()
        .args(args)
        .current_dir(dir)
        .env("GIT_COMMITTER_DATE", &date)
        .env("GIT_AUTHOR_DATE", &date)
        .status()
        .unwrap();
    assert!(s.success(), "git {:?} failed in {:?}", args, dir);
}

fn git_silent(dir: &std::path::Path, args: &[&str]) {
    let s = git_cmd()
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(s.success(), "git {:?} failed in {:?}", args, dir);
}

fn rev_parse_output(dir: &std::path::Path, args: &[&str]) -> String {
    let out = git_cmd().args(args).current_dir(dir).output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// Parses a `--json` run's stdout, which must be exactly one JSON line.
pub fn parse_single_json(stdout: &[u8]) -> serde_json::Value {
    let text = String::from_utf8(stdout.to_vec()).unwrap();
    assert_eq!(
        text.lines().count(),
        1,
        "stdout must be exactly one JSON line, got: {text:?}"
    );
    serde_json::from_str(&text).unwrap()
}

/// Assert `stdout` is an error envelope with `code`, and return its `data`.
pub fn assert_json_error_code(stdout: &[u8], code: &str) -> serde_json::Value {
    let json = parse_single_json(stdout);
    assert_eq!(json["ok"], false);
    assert_eq!(json["error"]["code"], code, "unexpected error: {json}");
    json["data"].clone()
}

/// Asserts that a failed `--json` run reported an error mentioning each of
/// `needles`.
pub fn assert_json_error(stdout: &[u8], needles: &[&str]) {
    let json = parse_single_json(stdout);
    assert_eq!(json["ok"], false);
    let message = json["error"]["message"].as_str().unwrap();
    for needle in needles {
        assert!(message.contains(needle), "unexpected error: {message}");
    }
}

/// A stand-in for a coding agent, run through `mate.llm.provider=custom`.
/// It finishes the rebase or merge in its worktree by keeping the branch's
/// side of each conflict, and writes a summary. `FAKE_AGENT` (words
/// separated by spaces) changes what it does:
/// `leave` (exit at once, the operation still in progress), `skip`
/// (`git rebase --skip` the conflicting commits), `add-commit`,
/// `amend` (append to `clean.txt` in the last commit), `reword` (change
/// the last commit's message), `move-branch=<name>`, `push=<remote branch>`,
/// `fetch`, `no-summary`, `exit=<code>`.
pub const FAKE_AGENT: &str = r#"#!/bin/sh
set -e
cat > /dev/null
has() { case " $FAKE_AGENT " in *" $1 "*) return 0;; esac; return 1; }
value() { for w in $FAKE_AGENT; do case "$w" in "$1"=*) echo "${w#*=}";; esac; done; }
rebasing() { [ -d "$(git rev-parse --git-path rebase-merge)" ] || [ -d "$(git rev-parse --git-path rebase-apply)" ]; }
merging() { [ -f "$(git rev-parse --git-path MERGE_HEAD)" ]; }
has leave && exit 0
rounds=0
while rebasing || merging; do
  rounds=$((rounds + 1)); [ "$rounds" -gt 20 ] && exit 99
  files=$(git diff --name-only --diff-filter=U)
  if rebasing; then
    if has skip; then git rebase --skip >/dev/null 2>&1 || true; continue; fi
    if [ -n "$files" ]; then git checkout --theirs -- $files; git add -- $files; fi
    git rebase --continue >/dev/null 2>&1 || true
  else
    if [ -n "$files" ]; then git checkout --ours -- $files; git add -- $files; fi
    git commit -q --no-edit
  fi
done
if has amend; then echo amended >> clean.txt; git commit -q -a --amend --no-edit; fi
if has reword; then git commit -q --amend -m "Reworded by agent"; fi
if has add-commit; then echo agent > agent.txt; git add agent.txt; git commit -q -m "Fix by agent"; fi
b=$(value move-branch); if [ -n "$b" ]; then git branch -f "$b" HEAD; fi
p=$(value push); if [ -n "$p" ]; then git push -q origin "HEAD:refs/heads/$p"; fi
if has fetch; then git fetch -q origin; fi
has no-summary || echo "Kept the branch's side of file.txt." > "$GIT_MATE_SUMMARY_FILE"
code=$(value exit)
exit "${code:-0}"
"#;

/// Install [`FAKE_AGENT`] as the agent of the repository at `dir`. Keep the
/// returned directory alive while it is used.
pub fn install_fake_agent(dir: &std::path::Path) -> TempDir {
    use std::os::unix::fs::PermissionsExt;
    let agent_dir = TempDir::new().unwrap();
    let script = agent_dir.path().join("agent.sh");
    std::fs::write(&script, FAKE_AGENT).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    git(dir, &["config", "mate.llm.provider", "custom"]);
    git(
        dir,
        &["config", "mate.llm.command", script.to_str().unwrap()],
    );
    agent_dir
}
