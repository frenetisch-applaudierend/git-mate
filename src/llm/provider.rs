//! Coding-agent CLIs that git-mate runs as subprocesses (`mate.llm.*`).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Environment variable naming the file the agent writes its summary to.
pub const SUMMARY_FILE_ENV: &str = "GIT_MATE_SUMMARY_FILE";
/// Environment variable holding the prompt, for `custom` commands.
pub const PROMPT_ENV: &str = "GIT_MATE_PROMPT";
/// Environment variable holding `mate.llm.model`, for `custom` commands.
pub const MODEL_ENV: &str = "GIT_MATE_MODEL";

/// Tools Claude may use without asking. Everything else is denied, since
/// nobody is there to answer a permission prompt.
const CLAUDE_ALLOWED_TOOLS: &str = "Bash,Read,Edit,Write,Glob,Grep";
const CLAUDE_DENIED_TOOLS: &str = "Bash(git push:*)";

/// The agent CLIs git-mate knows how to drive, in the order the
/// `llm_not_configured` hint lists them. Only Claude for now; another CLI
/// needs a [`Provider`] variant, its invocation and an entry here.
const KNOWN_CLIS: [&str; 1] = ["claude"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provider {
    Claude,
    /// `mate.llm.command`, run with `sh -c`.
    Custom {
        command: String,
    },
}

impl Provider {
    pub fn name(&self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Custom { .. } => "custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub provider: Provider,
    /// `mate.llm.model`, passed through to the CLI as is.
    pub model: Option<String>,
}

impl Config {
    /// Read `mate.llm.*`. Fails with `llm_not_configured` when no provider is
    /// set, naming the supported CLIs found on `PATH`.
    pub fn read() -> Result<Config, crate::output::CommandError> {
        let read = crate::git::config::read_string;
        let parsed = parse(
            read("mate.llm.provider").as_deref(),
            read("mate.llm.command").as_deref(),
            read("mate.llm.model").as_deref(),
        )?;
        parsed.ok_or_else(|| {
            let available = available_clis();
            crate::output::CommandError::with_data(
                not_configured_message(&available),
                "llm_not_configured",
                serde_json::json!({ "setting": "mate.llm.provider", "available": available }),
            )
        })
    }

    /// The command line that runs the agent on `prompt`. The agent is told
    /// where to write its summary through [`SUMMARY_FILE_ENV`].
    pub fn invocation(&self, prompt: &str, summary_file: &Path) -> Invocation {
        let mut env = vec![(
            SUMMARY_FILE_ENV.to_string(),
            summary_file.display().to_string(),
        )];
        let model = self.model.as_deref();
        let (program, args, stdin) = match &self.provider {
            Provider::Claude => {
                let mut args = vec!["-p".to_string(), prompt.to_string()];
                push_model(&mut args, model);
                // The tool lists are variadic, so they go last: anything after
                // them would be read as another tool name.
                args.extend([
                    "--allowedTools".to_string(),
                    CLAUDE_ALLOWED_TOOLS.to_string(),
                    "--disallowedTools".to_string(),
                    CLAUDE_DENIED_TOOLS.to_string(),
                ]);
                ("claude".to_string(), args, None)
            }
            Provider::Custom { command } => {
                env.push((PROMPT_ENV.to_string(), prompt.to_string()));
                if let Some(model) = model {
                    env.push((MODEL_ENV.to_string(), model.to_string()));
                }
                (
                    "sh".to_string(),
                    vec!["-c".to_string(), command.clone()],
                    Some(prompt.to_string()),
                )
            }
        };
        Invocation {
            program,
            args,
            env,
            stdin,
        }
    }
}

fn push_model(args: &mut Vec<String>, model: Option<&str>) {
    if let Some(model) = model {
        args.extend(["--model".to_string(), model.to_string()]);
    }
}

/// `None` when no provider is configured.
fn parse(
    provider: Option<&str>,
    command: Option<&str>,
    model: Option<&str>,
) -> Result<Option<Config>, String> {
    let Some(provider) = provider.map(str::trim).filter(|p| !p.is_empty()) else {
        return Ok(None);
    };
    let provider = match provider.to_ascii_lowercase().as_str() {
        "claude" => Provider::Claude,
        "custom" => {
            let command = command.map(str::trim).filter(|c| !c.is_empty()).ok_or(
                "mate.llm.provider is \"custom\" but mate.llm.command is not set".to_string(),
            )?;
            Provider::Custom {
                command: command.to_string(),
            }
        }
        _ => {
            return Err(format!(
                "invalid value for mate.llm.provider: {provider:?}; expected \"claude\" or \"custom\""
            ));
        }
    };
    let model = model
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_string);
    Ok(Some(Config { provider, model }))
}

fn not_configured_message(available: &[&str]) -> String {
    let hint = match available {
        [] => format!(
            "install {} or set mate.llm.provider=custom and mate.llm.command",
            KNOWN_CLIS.join(" or ")
        ),
        [only] => format!("e.g. git config mate.llm.provider {only}"),
        [first, ..] => format!(
            "found {} on PATH, e.g. git config mate.llm.provider {first}",
            available.join(", ")
        ),
    };
    format!("no coding agent configured for --resolve (mate.llm.provider); {hint}")
}

fn available_clis() -> Vec<&'static str> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    KNOWN_CLIS
        .into_iter()
        .filter(|cli| dirs.iter().any(|dir| is_executable(&dir.join(cli))))
        .collect()
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file() || path.with_extension("exe").is_file()
}

/// A command line ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub program: String,
    pub args: Vec<String>,
    /// Added to the agent's environment.
    pub env: Vec<(String, String)>,
    /// Written to the agent's stdin, which is then closed. `None` gives it an
    /// empty stdin, so a CLI that wants to ask something fails fast.
    pub stdin: Option<String>,
}

impl Invocation {
    /// Start the agent in `cwd`, its stdout and stderr going to `log_path`.
    /// It stays in git-mate's process group, so Ctrl-C reaches both.
    pub fn spawn(&self, cwd: &Path, log_path: &Path) -> Result<RunningAgent, String> {
        let log = std::fs::File::create(log_path)
            .map_err(|e| format!("failed to create {}: {e}", log_path.display()))?;
        let log_err = log
            .try_clone()
            .map_err(|e| format!("failed to open {}: {e}", log_path.display()))?;
        let mut child = std::process::Command::new(&self.program)
            .args(&self.args)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .current_dir(cwd)
            .stdin(if self.stdin.is_some() {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(log)
            .stderr(log_err)
            .spawn()
            .map_err(|e| format!("failed to run {}: {e}", self.program))?;
        let started = Instant::now();
        if let (Some(input), Some(mut pipe)) = (self.stdin.clone(), child.stdin.take()) {
            // A thread, so a command that never reads stdin can't block us
            // once the pipe buffer is full; dropping the pipe closes it.
            std::thread::spawn(move || {
                use std::io::Write;
                let _ = pipe.write_all(input.as_bytes());
            });
        }
        Ok(RunningAgent {
            child: Some(child),
            started,
        })
    }
}

/// An agent that is running. Dropping it before [`RunningAgent::wait`]
/// returns (an early return or a panic unwinding) kills the agent.
pub struct RunningAgent {
    child: Option<std::process::Child>,
    started: Instant,
}

impl RunningAgent {
    pub fn pid(&self) -> u32 {
        self.child.as_ref().map_or(0, std::process::Child::id)
    }

    /// Wait for the agent to exit.
    pub fn wait(mut self) -> Result<AgentRun, String> {
        let mut child = self.child.take().expect("child is present until waited");
        let status = child
            .wait()
            .map_err(|e| format!("failed to wait for the agent: {e}"))?;
        Ok(AgentRun {
            exit_code: status.code(),
            duration: self.started.elapsed(),
        })
    }
}

impl Drop for RunningAgent {
    fn drop(&mut self) {
        if let Some(child) = &mut self.child {
            // Its children first: once it is gone, they can't be found by
            // their parent any more.
            signal_children(child.id(), "KILL");
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Send `signal` (e.g. `TERM`) to the direct children of `pid`, such as the
/// commands `sh -c` runs for a custom agent, which killing `pid` alone leaves
/// running. Best effort: does nothing where `pkill` isn't available.
pub fn signal_children(pid: u32, signal: &str) {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("pkill")
            .args([&format!("-{signal}"), "-P", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    let _ = (pid, signal);
}

/// How an agent run ended.
#[derive(Debug)]
pub struct AgentRun {
    /// `None` when the agent was killed by a signal.
    pub exit_code: Option<i32>,
    pub duration: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(provider: Provider, model: Option<&str>) -> Config {
        Config {
            provider,
            model: model.map(str::to_string),
        }
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_without_provider_is_not_configured() {
        assert_eq!(parse(None, None, Some("opus")), Ok(None));
        assert_eq!(parse(Some("  "), None, None), Ok(None));
    }

    #[test]
    fn parse_known_providers_case_insensitively() {
        assert_eq!(
            parse(Some("Claude"), None, None),
            Ok(Some(config(Provider::Claude, None)))
        );
        assert_eq!(
            parse(Some("claude"), None, Some(" opus ")),
            Ok(Some(config(Provider::Claude, Some("opus"))))
        );
        assert_eq!(
            parse(Some("claude"), None, Some("")),
            Ok(Some(config(Provider::Claude, None)))
        );
    }

    #[test]
    fn parse_custom_needs_a_command() {
        assert_eq!(
            parse(Some("custom"), Some("./agent.sh --fast"), None),
            Ok(Some(config(
                Provider::Custom {
                    command: "./agent.sh --fast".to_string()
                },
                None
            )))
        );
        assert!(parse(Some("custom"), None, None).is_err());
        assert!(parse(Some("custom"), Some(" "), None).is_err());
    }

    #[test]
    fn parse_rejects_unknown_provider() {
        for provider in ["gpt", "copilot", "opencode"] {
            let err = parse(Some(provider), None, None).unwrap_err();
            assert!(err.contains("mate.llm.provider"), "{err}");
        }
    }

    #[test]
    fn claude_invocation_denies_push_and_keeps_tool_lists_last() {
        let inv = config(Provider::Claude, Some("opus")).invocation("PROMPT", Path::new("/s"));
        assert_eq!(inv.program, "claude");
        assert_eq!(
            inv.args,
            strings(&[
                "-p",
                "PROMPT",
                "--model",
                "opus",
                "--allowedTools",
                CLAUDE_ALLOWED_TOOLS,
                "--disallowedTools",
                "Bash(git push:*)",
            ])
        );
        assert_eq!(inv.stdin, None);
        assert_eq!(
            inv.env,
            vec![(SUMMARY_FILE_ENV.to_string(), "/s".to_string())]
        );
    }

    #[test]
    fn custom_invocation_passes_prompt_on_stdin_and_in_env() {
        let custom = Provider::Custom {
            command: "./agent.sh".to_string(),
        };
        let inv = config(custom, Some("m")).invocation("PROMPT", Path::new("/s"));
        assert_eq!(inv.program, "sh");
        assert_eq!(inv.args, strings(&["-c", "./agent.sh"]));
        assert_eq!(inv.stdin.as_deref(), Some("PROMPT"));
        assert_eq!(
            inv.env,
            vec![
                (SUMMARY_FILE_ENV.to_string(), "/s".to_string()),
                (PROMPT_ENV.to_string(), "PROMPT".to_string()),
                (MODEL_ENV.to_string(), "m".to_string()),
            ]
        );
    }

    #[test]
    fn not_configured_message_names_what_is_installed() {
        assert!(
            not_configured_message(&[]).contains("install claude or set mate.llm.provider=custom")
        );
        assert!(
            not_configured_message(&["claude"]).contains("git config mate.llm.provider claude")
        );
    }

    #[cfg(unix)]
    #[test]
    fn custom_agent_runs_in_cwd_with_prompt_and_summary_file() {
        let dir = tempfile::tempdir().unwrap();
        let summary = dir.path().join("summary.txt");
        let log = dir.path().join("agent.log");
        let custom = Provider::Custom {
            command: concat!(
                "cat > stdin.txt; printf %s \"$GIT_MATE_PROMPT\" > env.txt; ",
                "echo done > \"$GIT_MATE_SUMMARY_FILE\"; echo to-log; exit 3"
            )
            .to_string(),
        };
        let agent = config(custom, None)
            .invocation("fix it", &summary)
            .spawn(dir.path(), &log)
            .unwrap();
        assert_ne!(agent.pid(), 0);
        let run = agent.wait().unwrap();
        assert_eq!(run.exit_code, Some(3));
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert_eq!(read("stdin.txt"), "fix it");
        assert_eq!(read("env.txt"), "fix it");
        assert_eq!(read("summary.txt"), "done\n");
        assert_eq!(read("agent.log"), "to-log\n");
    }

    #[cfg(unix)]
    fn is_alive(pid: &str) -> bool {
        // A zombie still answers `kill -0`, so give it time to be reaped.
        for _ in 0..50 {
            let alive = std::process::Command::new("kill")
                .args(["-0", pid])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success();
            if !alive {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        true
    }

    #[cfg(unix)]
    #[test]
    fn dropping_a_running_agent_kills_it_and_its_children() {
        let dir = tempfile::tempdir().unwrap();
        let custom = Provider::Custom {
            command: "sleep 30 & echo $! > child.pid; wait".to_string(),
        };
        let agent = config(custom, None)
            .invocation("", &dir.path().join("summary.txt"))
            .spawn(dir.path(), &dir.path().join("agent.log"))
            .unwrap();
        let pid = agent.pid();
        let child_pid = dir.path().join("child.pid");
        let mut child = String::new();
        for _ in 0..50 {
            child = std::fs::read_to_string(&child_pid).unwrap_or_default();
            if child.ends_with('\n') {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let child = child.trim().to_string();
        assert!(!child.is_empty(), "the agent didn't start its child");
        drop(agent);
        assert!(!is_alive(&pid.to_string()));
        assert!(!is_alive(&child), "the agent's child survived");
    }
}
