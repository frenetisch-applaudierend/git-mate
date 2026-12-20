//! The review of one resolution: its commit table, what the agent said and
//! what is wrong, and the prompt that accepts, rejects or keeps it.

use console::{Key, Term, style};

use crate::output::CommandError;
use crate::resolution::{CommitStatus, Report};

/// The shortcut letters of the review prompt, in the order shown.
const CHOICES: &[(char, Choice)] = &[
    ('a', Choice::Accept),
    ('d', Choice::Diff),
    ('o', Choice::Open),
    ('l', Choice::Later),
    ('r', Choice::Reject),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Choice {
    Accept,
    Diff,
    Open,
    Later,
    Reject,
}

impl Choice {
    fn label(self) -> &'static str {
        match self {
            Choice::Accept => "accept",
            Choice::Diff => "diff",
            Choice::Open => "open",
            Choice::Later => "later",
            Choice::Reject => "reject",
        }
    }
}

/// How much of the agent's summary to show.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Summary {
    Full,
    /// The first lines, with a pointer to `resolve show` for the rest.
    Short,
    /// None: it was just printed.
    Omit,
}

/// `resolve show`, and the top of the review prompt.
pub fn print(r: &Report, summary: Summary) {
    let duration = r
        .duration_ms
        .map(|ms| format!(" ({})", super::resolve_report::duration(ms)))
        .unwrap_or_default();
    let by = match r.resolved_by {
        crate::resolution::ResolvedBy::Agent => format!("conflicts resolved by {}", r.provider),
        crate::resolution::ResolvedBy::Git => "completed by git without conflicts".to_string(),
    };
    let done = match r.strategy {
        crate::llm::Operation::Rebase => format!("rebased onto {}", r.base),
        crate::llm::Operation::Merge => format!("merged {}", r.base),
    };
    eprintln!(
        "{}: {done}, {by}{duration} {}",
        style(&r.branch).bold(),
        style(format!("[{}]", r.status)).dim()
    );
    if r.status == "running" || r.status == "orphaned" {
        eprintln!(
            "  {}",
            style(if r.status == "running" {
                "the agent is still working on it"
            } else {
                "the agent is still running, but git-mate was interrupted; reject it to stop the agent"
            })
            .yellow()
        );
    }
    print_commits(r);
    eprintln!();
    eprintln!(
        "  {} {}",
        style("worktree:").dim(),
        crate::output::display_path(&r.worktree)
    );
    if let Some(text) = r.summary.as_deref().filter(|_| summary != Summary::Omit) {
        const SHORT: usize = 8;
        eprintln!();
        eprintln!("  {}", style("Agent says:").dim());
        let lines: Vec<&str> = text.lines().collect();
        let shown = if summary == Summary::Short {
            SHORT
        } else {
            lines.len()
        };
        for line in lines.iter().take(shown) {
            eprintln!("    {line}");
        }
        if lines.len() > shown {
            eprintln!(
                "    {}",
                style(format!("… see git mate resolve show {}", r.branch)).dim()
            );
        }
    }
    if !r.failures.is_empty() || !r.warnings.is_empty() {
        eprintln!();
    }
    for failure in &r.failures {
        eprintln!("  {} {}", style("✗").red(), failure.message);
    }
    for warning in &r.warnings {
        eprintln!("  {} {}", style("⚠").yellow(), warning.message);
    }
}

fn print_commits(r: &Report) {
    if r.commits.is_empty() {
        return;
    }
    eprintln!();
    let column = r
        .commits
        .iter()
        .map(|c| console::measure_text_width(&c.subject))
        .max()
        .unwrap_or(0)
        .min(50);
    for c in &r.commits {
        let glyph = match c.status {
            CommitStatus::Clean => style("=").dim(),
            CommitStatus::Resolved => style("✎").cyan(),
            CommitStatus::Modified => style("±").yellow(),
            CommitStatus::Added => style("+").green(),
            CommitStatus::Dropped => style("✗").red(),
            CommitStatus::Upstream => style("↑").dim(),
        };
        let sha = c
            .rewritten
            .as_deref()
            .or(c.original.as_deref())
            .unwrap_or("");
        let subject = console::truncate_str(&c.subject, column, "…");
        let padding = " ".repeat(column.saturating_sub(console::measure_text_width(&subject)));
        let note = match c.status {
            CommitStatus::Clean => String::new(),
            CommitStatus::Upstream => format!("already in {}", r.base),
            status if c.files.is_empty() => status.as_str().to_string(),
            status => format!("{}  {}", status.as_str(), c.files.join(", ")),
        };
        let sha = style(&sha[..sha.len().min(7)]).dim();
        if note.is_empty() {
            eprintln!("    {glyph}  {sha}  {subject}");
        } else {
            eprintln!(
                "    {glyph}  {sha}  {subject}{padding}  {}",
                style(note).dim()
            );
        }
    }
}

/// Show `r` and ask what to do with it, until it is decided or left for
/// later. Accepting and rejecting print their result; failures to do so
/// are returned. Without a terminal it does nothing.
pub fn review(r: &Report, summary: Summary) -> Result<(), CommandError> {
    if !super::confirm::can_ask() {
        return Ok(());
    }
    print(r, summary);
    let choices: Vec<(char, Choice)> = CHOICES
        .iter()
        .copied()
        .filter(|(_, c)| available(r, *c))
        .collect();
    loop {
        let Some(choice) = ask(&choices) else {
            return Ok(());
        };
        match choice {
            Choice::Accept => {
                let accepted = crate::resolution::accept(&r.branch)?;
                super::resolve_report::print_accepted(&accepted);
                return Ok(());
            }
            Choice::Reject => {
                let rejected = crate::resolution::reject(&r.branch)?;
                super::resolve_report::print_rejected(&rejected);
                return Ok(());
            }
            Choice::Open => {
                open(r);
                return Ok(());
            }
            Choice::Later => return Ok(()),
            Choice::Diff => page_diffs(r)?,
        }
    }
}

fn available(r: &Report, choice: Choice) -> bool {
    match choice {
        Choice::Accept => r.status == "pending",
        Choice::Diff => r.commits.iter().any(|c| c.needs_review()),
        Choice::Open => r.worktree.exists(),
        Choice::Later => true,
        Choice::Reject => r.status != "running",
    }
}

/// Wait for one of `choices`' letters; `None` for later (Esc, Ctrl-C, EOF).
/// Enter picks nothing.
fn ask(choices: &[(char, Choice)]) -> Option<Choice> {
    let term = Term::stderr();
    let prompt: Vec<String> = choices
        .iter()
        .map(|(letter, choice)| {
            let label = choice.label();
            format!(
                "{}{}",
                style(format!("[{letter}]")).cyan().bold(),
                &label[letter.len_utf8()..]
            )
        })
        .collect();
    eprintln!();
    let _ = term.write_str(&format!("  {}  ", prompt.join("  ")));
    let picked = loop {
        match term.read_key() {
            Ok(Key::Char(c)) => {
                if let Some(&(_, choice)) = choices
                    .iter()
                    .find(|(letter, _)| *letter == c.to_ascii_lowercase())
                {
                    break Some(choice);
                }
            }
            Ok(Key::Escape | Key::CtrlC) | Err(_) => break None,
            Ok(_) => {}
        }
    };
    let _ = term.write_line(picked.unwrap_or(Choice::Later).label());
    picked
}

/// Move the shell into the hidden worktree.
pub fn open(r: &Report) {
    crate::shell_protocol::emit_cd(&r.worktree);
    crate::output::info(&format!(
        "The hidden worktree of {} is {}; accept or reject it from there with git mate resolve accept|reject",
        style(&r.branch).bold(),
        crate::output::display_path(&r.worktree)
    ));
}

/// Page the diffs of the commits that need a review, one after another.
fn page_diffs(r: &Report) -> Result<(), CommandError> {
    let mut text = String::new();
    for c in r.commits.iter().filter(|c| c.needs_review()) {
        let sha = c
            .rewritten
            .as_deref()
            .or(c.original.as_deref())
            .unwrap_or("");
        let what = match c.status {
            CommitStatus::Resolved | CommitStatus::Modified => {
                "against what git makes of it, conflict markers included"
            }
            CommitStatus::Added => "new",
            _ => "missing from the result",
        };
        text.push_str(&format!(
            "{}\n",
            style(format!(
                "━━ {} {} {} ({what})",
                c.status.as_str(),
                &sha[..sha.len().min(7)],
                c.subject
            ))
            .bold()
            .force_styling(true)
        ));
        text.push_str(&c.patch(true)?.unwrap_or_default());
        text.push('\n');
    }
    let pager = crate::git::git_output(&["var", "GIT_PAGER"])
        .map(|p| p.trim().to_string())
        .unwrap_or_else(|_| "less".to_string());
    if pager.is_empty() || pager == "cat" {
        eprint!("{text}");
        return Ok(());
    }
    let mut command = std::process::Command::new("sh");
    command
        .args(["-c", &pager])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::inherit());
    if std::env::var_os("LESS").is_none() {
        command.env("LESS", "FRX");
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not run the pager {pager}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write as _;
        // The pager may quit before reading everything.
        let _ = stdin.write_all(text.as_bytes());
    }
    let _ = child.wait();
    Ok(())
}
