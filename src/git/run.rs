static VERBOSE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub fn set_verbose(v: bool) {
    let _ = VERBOSE.set(v);
}

pub fn is_verbose() -> bool {
    *VERBOSE.get().unwrap_or(&false)
}

/// A git command that never asks for a username or password: git does so on the
/// terminal even when its output is captured, where a spinner hides the question
/// or a `--json` caller can't answer it. Credential helpers still do.
fn git(args: &[&str]) -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command.args(args).env("GIT_TERMINAL_PROMPT", "0");
    if matches!(args.first(), Some(&("fetch" | "ls-remote" | "push"))) {
        // `is_sign_in_failure` goes by git's English messages.
        command.env("LC_ALL", "C.UTF-8").env_remove("LANGUAGE");
    }
    command
}

/// Whether git failed because no credential helper had a username and password
/// for the remote, or the remote refused them.
fn is_sign_in_failure(stderr: &str) -> bool {
    [
        "could not read Username",
        "could not read Password",
        "Authentication failed for",
    ]
    .iter()
    .any(|message| stderr.contains(message))
}

fn sign_in_error(args: &[&str]) -> String {
    format!(
        "`git {}` couldn't sign in to the remote; for GitHub, run `gh auth login`, then try again",
        args.join(" ")
    )
}

pub(crate) fn run_output(args: &[&str]) -> Result<String, String> {
    let output = git(args)
        .stderr(if is_verbose() {
            std::process::Stdio::inherit()
        } else {
            std::process::Stdio::piped()
        })
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else if is_verbose() {
        Err(format!("`git {}` failed", args.join(" ")))
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        if stderr.is_empty() {
            Err(format!("`git {}` failed", args.join(" ")))
        } else if is_sign_in_failure(stderr) {
            Err(sign_in_error(args))
        } else {
            Err(format!("`git {}` failed: {stderr}", args.join(" ")))
        }
    }
}

pub(crate) fn run(args: &[&str]) -> Result<(), String> {
    if is_verbose() {
        // Git's stdout goes to our stderr so it can never corrupt the single
        // JSON document a `--json` invocation writes to stdout.
        let status = git(args)
            .stdout(std::io::stderr())
            .status()
            .map_err(|e| format!("failed to run git: {e}"))?;
        return if status.success() {
            Ok(())
        } else {
            Err(format!("`git {}` failed", args.join(" ")))
        };
    }
    let output = git(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        if stderr.is_empty() {
            Err(format!("`git {}` failed", args.join(" ")))
        } else if is_sign_in_failure(stderr) {
            Err(sign_in_error(args))
        } else {
            Err(format!("`git {}` failed: {stderr}", args.join(" ")))
        }
    }
}
