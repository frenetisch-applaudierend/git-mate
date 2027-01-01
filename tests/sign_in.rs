//! A remote that wants a sign-in git can't provide. Git asks for a username on
//! `/dev/tty` even when its output is captured, so these run git-mate on a real
//! pseudo-terminal: without one there is nobody to ask, and nothing to wait on.

mod common;
use common::*;
use expectrl::process::unix::WaitStatus;
use expectrl::{Eof, Expect, Session};
use std::io::{BufRead, BufReader, Write};

/// An HTTP remote that answers every request with a 401. Returns its URL; the
/// serving thread ends with the test process.
fn locked_remote() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/repo.git", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut request = BufReader::new(stream.try_clone().unwrap()).lines();
            while matches!(request.next(), Some(Ok(line)) if !line.is_empty()) {}
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\n\
                  WWW-Authenticate: Basic realm=\"test\"\r\n\
                  Content-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    url
}

/// Run git-mate on a terminal and return its exit code and what it printed,
/// failing if it waits for input. Nothing but the terminal is left to ask: no
/// credential helpers, askpass programs or proxies.
fn on_terminal(dir: &std::path::Path, args: &[&str]) -> (i32, String) {
    let mut cmd = std::process::Command::new(assert_cmd::cargo::cargo_bin!("git-mate"));
    cmd.args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .env("TERM", "xterm")
        .env_remove("GIT_TERMINAL_PROMPT")
        .env_remove("GIT_ASKPASS")
        .env_remove("SSH_ASKPASS")
        .env_remove("GIT_MATE_PROTO");
    let mut session = Session::spawn(cmd).expect("spawn git-mate on a pty");
    session.set_expect_timeout(Some(std::time::Duration::from_secs(10)));
    let printed = session
        .expect(Eof)
        .expect("git-mate finishes instead of waiting for a username");
    let printed = String::from_utf8_lossy(printed.as_bytes()).into_owned();
    match session.get_process().wait().unwrap() {
        WaitStatus::Exited(_, code) => (code, printed),
        other => panic!("git-mate didn't exit normally: {other:?}"),
    }
}

/// Run git-mate with `--json` on a terminal and assert that it failed for want
/// of a sign-in.
fn assert_sign_in_error(dir: &std::path::Path, args: &[&str]) {
    let (code, printed) = on_terminal(dir, &[args, &["--json"]].concat());
    assert_eq!(code, 1, "{printed}");
    assert_json_error(printed.as_bytes(), &["couldn't sign in", "gh auth login"]);
}

fn repo_with_locked_fetch() -> RepoWithRemote {
    let repo = RepoWithRemote::new();
    repo.local_git(&["remote", "set-url", "origin", &locked_remote()]);
    repo
}

#[test]
fn sync_fails_instead_of_waiting_behind_its_spinner() {
    let repo = repo_with_locked_fetch();
    let (code, printed) = on_terminal(repo.local_path(), &["sync"]);
    assert_eq!(code, 1, "{printed}");
}

#[test]
fn sync_reports_the_failed_sign_in() {
    let repo = repo_with_locked_fetch();
    assert_sign_in_error(repo.local_path(), &["sync"]);
}

#[test]
fn new_reports_the_failed_sign_in_and_creates_nothing() {
    let repo = repo_with_locked_fetch();
    assert_sign_in_error(repo.local_path(), &["new", "feature"]);
    assert!(!repo.local_branch_exists("feature"));
}

#[test]
fn checkout_reports_the_failed_sign_in() {
    let repo = repo_with_locked_fetch();
    assert_sign_in_error(repo.local_path(), &["checkout", "unknown"]);
    assert_eq!(repo.local_current_branch(), "main");
}

#[test]
fn update_reports_the_failed_sign_in() {
    let repo = repo_with_locked_fetch();
    repo.local_git(&["checkout", "-b", "feature"]);
    assert_sign_in_error(repo.local_path(), &["update"]);
}

#[test]
fn update_reports_a_push_that_needs_a_sign_in() {
    let repo = RepoWithRemote::new();
    repo.local_git(&["config", "remote.origin.pushurl", &locked_remote()]);
    repo.local_git(&["checkout", "-b", "feature"]);
    repo.local_git(&["commit", "--allow-empty", "-m", "work"]);

    let (code, printed) = on_terminal(repo.local_path(), &["update", "--push=ff", "--json"]);
    // A failed push is reported with its branch, not as a failed update.
    assert_eq!(code, 0, "{printed}");
    let json = parse_single_json(printed.as_bytes());
    let branch = &json["data"]["branches"][0];
    assert_eq!(branch["push"], "failed", "{json}");
    let reason = branch["pushReason"].as_str().unwrap();
    assert!(reason.contains("couldn't sign in"), "{json}");
}
