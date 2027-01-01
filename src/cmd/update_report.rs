//! What `git mate update` did to each branch, as reported in `--json` and
//! printed for humans.

use console::{Style, style};

/// How the base is brought into a branch.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Strategy {
    /// Rebase the branch onto its base.
    Rebase,
    /// Merge the base into the branch.
    Merge,
}

/// A branch's stacked parent that is behind its own base but wasn't updated.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParentBehind {
    pub branch: String,
    pub base: String,
    pub behind: usize,
}

/// What happened to a branch. Serialized verbatim for `--json`.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateOutcome {
    pub branch: String,
    /// `up-to-date`, `rebased`, `merged`, `resolved` (an agent resolved
    /// its conflicts; the result waits for review), `would-resolve`
    /// (`--dry-run --resolve`), `skipped` or `failed`.
    pub action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_source: Option<crate::git::BaseSource>,
    /// The stacked parent whose changes already landed in the base.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_parent: Option<String>,
    pub strategy: Strategy,
    /// Commits the base had that the branch didn't, before updating.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind: Option<usize>,
    /// Commits its own upstream had that the branch didn't, and that it was
    /// fast-forwarded to before updating.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast_forwarded: Option<usize>,
    /// Uncommitted changes could not be reapplied and were left in the stash.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stash_kept: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_behind: Option<ParentBehind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// `pushed`, `forced`, `up-to-date`, `needs-force-push`, `declined`,
    /// `no-remote`, `skipped` (see `push_reason`) or `failed`, when pushing
    /// was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub push_reason: Option<String>,
    /// The resolution an agent made of its conflicts (`resolved`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<crate::resolution::Report>,
    #[serde(skip)]
    pub dry_run: bool,
    /// Where the branch was before updating.
    #[serde(skip)]
    pub old_tip: Option<String>,
}

impl UpdateOutcome {
    pub fn new(branch: &str, strategy: Strategy, dry_run: bool) -> Self {
        Self {
            branch: branch.to_string(),
            action: "skipped",
            base: None,
            base_source: None,
            merged_parent: None,
            strategy,
            behind: None,
            fast_forwarded: None,
            stash_kept: false,
            parent_behind: None,
            reason: None,
            hint: None,
            push: None,
            push_reason: None,
            resolution: None,
            dry_run,
            old_tip: None,
        }
    }

    pub fn with_base(mut self, base: &crate::git::Base) -> Self {
        self.base = Some(base.branch.clone());
        self.base_source = Some(base.source);
        self.merged_parent = base.merged_parent.clone();
        self
    }

    pub fn skipped(mut self, reason: impl Into<String>, hint: Option<String>) -> Self {
        self.action = "skipped";
        self.reason = Some(reason.into());
        self.hint = hint;
        self
    }

    pub fn failed(mut self, error: impl Into<String>) -> Self {
        self.action = "failed";
        self.reason = Some(error.into());
        self
    }

    fn needs_attention(&self) -> bool {
        matches!(
            self.action,
            "skipped" | "failed" | "resolved" | "would-resolve"
        ) || self.stash_kept
            || matches!(self.push, Some("needs-force-push" | "failed"))
    }

    /// How the conflicts were resolved, if `--resolve=auto` accepted it.
    fn auto_resolved(&self) -> String {
        match &self.resolution {
            Some(r) => format!(", {}", super::resolve_report::accepted_detail(r)),
            None => String::new(),
        }
    }

    fn updated(&self) -> bool {
        matches!(self.action, "rebased" | "merged")
            || (self.action == "up-to-date" && self.fast_forwarded.is_some())
    }

    /// The text next to the branch name.
    fn detail(&self) -> String {
        let base = self.base.as_deref().unwrap_or("its base");
        let stacked = match (self.base_source, &self.merged_parent) {
            (Some(crate::git::BaseSource::Stacked), _) => " (stacked)".to_string(),
            (_, Some(parent)) => format!(" ({parent} was merged; dropped its commits)"),
            _ => String::new(),
        };
        let behind = match self.behind {
            Some(1) => ", 1 new commit".to_string(),
            Some(n) if n > 0 => format!(", {n} new commits"),
            _ => String::new(),
        };
        let would = if self.dry_run { "would be " } else { "" };
        let action = match self.action {
            "up-to-date" => format!("up to date with {base}{stacked}"),
            "rebased" => format!(
                "{would}rebased onto {base}{stacked}{behind}{}",
                self.auto_resolved()
            ),
            "merged" => format!(
                "{would}merged {base}{stacked}{behind}{}",
                self.auto_resolved()
            ),
            "resolved" => {
                return super::resolve_report::outcome_detail(self.resolution.as_ref(), base);
            }
            "would-resolve" => format!(
                "{}; would have the agent resolve it",
                self.reason.as_deref().unwrap_or("would conflict")
            ),
            _ => {
                return self
                    .reason
                    .as_deref()
                    .and_then(|r| r.lines().next())
                    .unwrap_or_default()
                    .to_string();
            }
        };
        let push = match self.push {
            Some("pushed") => format!(", {would}pushed"),
            Some("forced") => format!(", {would}force-pushed"),
            Some("needs-force-push") => ", needs a force-push".to_string(),
            Some("declined") => ", force-push declined".to_string(),
            Some("no-remote") => ", no remote to push to".to_string(),
            Some("skipped") => format!(
                ", not pushed: {}",
                self.push_reason.as_deref().unwrap_or_default()
            ),
            Some("failed") => format!(
                ", push failed: {}",
                self.push_reason
                    .as_deref()
                    .and_then(|r| r.lines().next())
                    .unwrap_or_default()
            ),
            _ => String::new(),
        };
        let fast_forwarded = match self.fast_forwarded {
            Some(n) => format!("{would}fast-forwarded to its upstream ({}), ", commits(n)),
            None => String::new(),
        };
        format!("{fast_forwarded}{action}{push}")
    }
}

pub fn print(outcomes: &[UpdateOutcome]) {
    let column = outcomes
        .iter()
        .map(|o| console::measure_text_width(&o.branch))
        .max()
        .unwrap_or(0);
    print_section(
        style("Updated").bold(),
        outcomes
            .iter()
            .filter(|o| o.updated() && !o.needs_attention()),
        column,
    );
    print_section(
        style("Needs attention").yellow().bold(),
        outcomes.iter().filter(|o| o.needs_attention()),
        column,
    );
    print_section(
        style("Up to date").dim().bold(),
        outcomes
            .iter()
            .filter(|o| o.action == "up-to-date" && !o.updated() && !o.needs_attention()),
        column,
    );

    let updated = outcomes.iter().filter(|o| o.updated()).count();
    let message = match (updated > 0, outcomes.first().is_some_and(|o| o.dry_run)) {
        (true, true) => "Would update (dry run).",
        (true, false) => "Updated.",
        (false, true) => "Already up to date (dry run).",
        (false, false) => "Already up to date.",
    };
    if updated > 0 || !outcomes.iter().any(UpdateOutcome::needs_attention) {
        eprintln!();
        crate::output::success(message);
    }
}

fn print_section<'a>(
    title: console::StyledObject<&str>,
    outcomes: impl Iterator<Item = &'a UpdateOutcome>,
    column: usize,
) {
    let mut outcomes = outcomes.peekable();
    if outcomes.peek().is_none() {
        return;
    }
    eprintln!();
    eprintln!(" {title}");
    for outcome in outcomes {
        let dim = Style::new().dim();
        let (glyph, detail_style) = match outcome.action {
            "rebased" => (style("⤴").blue(), dim),
            "merged" => (style("⇄").blue(), dim),
            "resolved" | "would-resolve" => (style("✎").yellow(), Style::new()),
            "failed" => (style("✗").red().bold(), Style::new().red()),
            "skipped" => (style("⚠").yellow(), Style::new()),
            _ => (style("·").dim(), dim),
        };
        let padding =
            " ".repeat(column.saturating_sub(console::measure_text_width(&outcome.branch)));
        eprintln!(
            " {glyph} {}{padding}  {}",
            style(&outcome.branch).bold(),
            detail_style.apply_to(outcome.detail())
        );
        if let Some(parent) = &outcome.parent_behind {
            eprintln!(
                "     {}",
                style(format!(
                    "{} is {} behind {}; run: git mate update {} --stack",
                    parent.branch,
                    commits(parent.behind),
                    parent.base,
                    outcome.branch
                ))
                .dim()
            );
        }
        if outcome.stash_kept {
            eprintln!(
                "     {} {}",
                style("uncommitted changes could not be reapplied; restore with:").yellow(),
                style("git stash pop").cyan()
            );
        }
        if outcome.push == Some("needs-force-push") {
            eprintln!(
                "     {} {}",
                style("force-push with:").dim(),
                style(format!("git mate update {} --push=force", outcome.branch)).cyan()
            );
        }
        if let Some(resolution) = &outcome.resolution {
            super::resolve_report::print_outcome_lines(resolution);
        }
        if let Some(hint) = &outcome.hint {
            let label = if outcome.resolution.is_some() {
                "next:"
            } else {
                "resolve with:"
            };
            eprintln!("     {} {}", style(label).dim(), style(hint).cyan());
        }
    }
}

pub fn commits(n: usize) -> String {
    if n == 1 {
        "1 commit".to_string()
    } else {
        format!("{n} commits")
    }
}
