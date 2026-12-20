//! How resolutions are printed for humans.

use console::style;

use crate::resolution::Report;

/// The text next to the branch name in `update`'s report.
pub fn outcome_detail(resolution: Option<&Report>, base: &str) -> String {
    let Some(r) = resolution else {
        return "resolved".to_string();
    };
    let (by, duration) = by_and_duration(r);
    let verb = match r.strategy {
        crate::llm::Operation::Rebase => format!("rebase onto {base}"),
        crate::llm::Operation::Merge => format!("merge of {base}"),
    };
    match r.status {
        "pending" => format!("{verb} resolved {by}{duration}, waiting for review"),
        _ => format!("{verb} left unfinished {by}{duration}"),
    }
}

/// `conflicts resolved by claude (12s), accepted`, for a resolution
/// `update --resolve=auto` accepted.
pub fn accepted_detail(r: &Report) -> String {
    let (by, duration) = by_and_duration(r);
    match r.resolved_by {
        crate::resolution::ResolvedBy::Agent => {
            format!("conflicts resolved {by}{duration}, accepted")
        }
        crate::resolution::ResolvedBy::Git => format!("completed {by}"),
    }
}

fn by_and_duration(r: &Report) -> (String, String) {
    let by = match r.resolved_by {
        crate::resolution::ResolvedBy::Agent => format!("by {}", r.provider),
        crate::resolution::ResolvedBy::Git => "by git, without conflicts".to_string(),
    };
    let duration = r
        .duration_ms
        .map(duration)
        .map(|d| format!(" ({d})"))
        .unwrap_or_default();
    (by, duration)
}

/// The lines under the branch in `update`'s report: where to look (unless
/// it was accepted, and is gone), what the agent said, and what is wrong.
pub fn print_outcome_lines(r: &Report) {
    if r.accepted.is_none() {
        eprintln!(
            "     {} {}",
            style("worktree:").dim(),
            crate::output::display_path(&r.worktree)
        );
    }
    if let Some(summary) = &r.summary {
        const MAX_LINES: usize = 8;
        let lines: Vec<&str> = summary.lines().collect();
        for line in lines.iter().take(MAX_LINES) {
            eprintln!("     {} {line}", style("│").dim());
        }
        if lines.len() > MAX_LINES {
            eprintln!(
                "     {} {}",
                style("│").dim(),
                style(format!(
                    "… see {}",
                    r.worktree
                        .parent()
                        .unwrap_or(&r.worktree)
                        .join("summary.txt")
                        .display()
                ))
                .dim()
            );
        }
    }
    for failure in &r.failures {
        eprintln!("     {} {}", style("✗").red(), failure.message);
    }
    for warning in &r.warnings {
        eprintln!("     {} {}", style("⚠").yellow(), warning.message);
        for commit in &warning.commits {
            eprintln!(
                "         {} {}",
                style(&commit.original[..commit.original.len().min(7)]).dim(),
                commit.subject
            );
        }
    }
}

/// `git mate resolve` without a subcommand.
pub fn print_list(reports: &[Report]) {
    if reports.is_empty() {
        crate::output::success("No resolutions to review.");
        return;
    }
    let column = reports
        .iter()
        .map(|r| console::measure_text_width(&r.branch))
        .max()
        .unwrap_or(0);
    for r in reports {
        let padding = " ".repeat(column.saturating_sub(console::measure_text_width(&r.branch)));
        let status = match r.status {
            "pending" if r.warnings.is_empty() => style(r.status).green(),
            "pending" => style(r.status).yellow(),
            "running" => style(r.status).cyan(),
            _ => style(r.status).red(),
        };
        let notes = match (r.failures.len(), r.warnings.len()) {
            (0, 0) => String::new(),
            (0, w) => format!(", {w} warning{}", plural(w)),
            (f, _) => format!(", {f} problem{}", plural(f)),
        };
        eprintln!(
            " {}{padding}  {status}  {}",
            style(&r.branch).bold(),
            style(format!(
                "{} onto {}, {}{notes}",
                r.strategy.noun(),
                r.base,
                r.provider
            ))
            .dim()
        );
        if let Some(hint) = super::update_resolve::hint(&r.branch, status_of(r)) {
            eprintln!("   {} {}", style("next:").dim(), style(hint).cyan());
        }
    }
}

fn status_of(r: &Report) -> crate::resolution::Status {
    use crate::resolution::Status;
    match r.status {
        "running" => Status::Running,
        "orphaned" => Status::Orphaned,
        "pending" => Status::Pending,
        _ => Status::Failed,
    }
}

pub fn print_accepted(a: &crate::resolution::Accepted) {
    crate::output::success(&format!(
        "Accepted the resolution of {} ({} → {})",
        style(&a.branch).bold(),
        &a.old_tip[..a.old_tip.len().min(7)],
        &a.new_tip[..a.new_tip.len().min(7)]
    ));
    if a.stash_kept {
        eprintln!(
            "  {} {}",
            style("uncommitted changes could not be reapplied; restore with:").yellow(),
            style("git stash pop").cyan()
        );
    }
    if !a.skipped_children.is_empty() {
        eprintln!(
            "  {} {}",
            style("stacked on it, update them now:").dim(),
            style(format!("git mate update {}", a.skipped_children.join(" "))).cyan()
        );
    }
}

pub fn print_rejected(r: &crate::resolution::Rejected) {
    if r.stopped_agent {
        crate::output::info("Stopped the agent, which was still running");
    }
    crate::output::success(&format!(
        "Rejected the resolution of {}; the branch is unchanged",
        style(&r.branch).bold()
    ));
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// `2m 14s`, `48s`.
pub fn duration(ms: u64) -> String {
    let secs = ms / 1000;
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s}s"),
        (m, s) => format!("{m}m {s}s"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn duration_is_minutes_and_seconds() {
        assert_eq!(super::duration(800), "0s");
        assert_eq!(super::duration(48_000), "48s");
        assert_eq!(super::duration(134_000), "2m 14s");
    }
}
