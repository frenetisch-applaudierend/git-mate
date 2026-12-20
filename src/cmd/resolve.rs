use crate::output::CommandError;

#[derive(clap::Args)]
#[command(
    about = "Review conflict resolutions made by `git mate update --resolve`",
    long_about = "Review conflict resolutions made by `git mate update --resolve`.

`update --resolve` has a coding agent resolve a conflicting rebase or merge in a hidden
worktree under .git/mate/resolve/<branch>/worktree, and leaves the branch as it was. The
result is a resolution waiting for review: look at it in that worktree (fix it there if
needed, and commit), then accept or reject it. Until then, update and sync leave the
branch and the branches stacked on it alone, and finish refuses it.

Without a subcommand, lists the resolutions; on a terminal, with exactly one pending, it
opens its review instead: the commit table and what the agent said, then
[a]ccept [d]iff [o]pen [l]ater [r]eject (Enter picks nothing; Esc and Ctrl-C mean later).

`show` prints the commit table: each commit of the result next to the one it was made
from, as clean (what git makes of it on the new base), resolved (it conflicted; the files
that did), modified (it didn't conflict, but was changed anyway), added (new), dropped
(missing, and not in the base) or upstream (missing because the base already has it).
`show --json` adds each commit's patch: for resolved and modified commits the diff from
what git makes of the original, conflict markers included, to the result.

The subcommands take the branch, which defaults to the resolution whose hidden worktree
contains the current directory (for show and open, also to the only resolution). Run
from there, accept and reject move the shell to the branch's worktree (or the main
worktree) first.

To change the result before accepting it, `open` it, edit and commit: whatever is in the
hidden worktree when you accept is what lands. accept checks it again first, and refuses
if the branch moved since the agent started. It then updates the worktree the branch is
checked out in, keeping its uncommitted changes. The branches stacked on it are updated
by the next `git mate update`.

A resolution is `running` while the agent works, `pending` when it can be accepted,
`failed` when it can't as it is (e.g. the rebase is still in progress), and `orphaned`
when git-mate was interrupted but the agent is still running."
)]
pub struct ResolveArgs {
    #[command(subcommand)]
    command: Option<ResolveCommand>,
}

#[derive(clap::Subcommand)]
enum ResolveCommand {
    /// Show the commit table, what the agent said and what is wrong
    Show(BranchArg),
    /// Move the shell into the hidden worktree, to look at the resolution or fix it
    Open(BranchArg),
    /// Move the branch to the resolution and remove the hidden worktree
    Accept(BranchArg),
    /// Remove the hidden worktree, leaving the branch as it is
    Reject(BranchArg),
}

#[derive(clap::Args)]
struct BranchArg {
    /// The branch [default: the resolution whose hidden worktree contains the current directory]
    branch: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ListData {
    resolutions: Vec<crate::resolution::Report>,
}

pub fn run(args: ResolveArgs) -> Result<(), CommandError> {
    let json = crate::output::json_mode();
    match args.command {
        None => {
            let reports = crate::resolution::list()?
                .iter()
                .map(crate::resolution::report)
                .collect::<Result<Vec<_>, _>>()?;
            let pending: Vec<&crate::resolution::Report> =
                reports.iter().filter(|r| r.status == "pending").collect();
            if let [only] = pending.as_slice()
                && super::confirm::can_ask()
            {
                return super::resolve_review::review(only, super::resolve_review::Summary::Short);
            }
            if json {
                crate::output::emit_json_success(
                    "resolve",
                    ListData {
                        resolutions: reports,
                    },
                );
            } else {
                super::resolve_report::print_list(&reports);
            }
        }
        Some(ResolveCommand::Show(arg)) => {
            let mut report = report(&branch_or_only(arg)?)?;
            if json {
                crate::resolution::add_patches(&mut report.commits)?;
                crate::output::emit_json_success("resolve", report);
            } else {
                super::resolve_review::print(&report, super::resolve_review::Summary::Full);
            }
        }
        Some(ResolveCommand::Open(arg)) => {
            let report = report(&branch_or_only(arg)?)?;
            if !report.worktree.exists() {
                return Err(CommandError::branch(
                    format!(
                        "the hidden worktree of {} is gone; reject the resolution",
                        report.branch
                    ),
                    "worktree_missing",
                    &report.branch,
                ));
            }
            if json {
                crate::shell_protocol::emit_cd(&report.worktree);
                crate::output::emit_json_success(
                    "resolve",
                    serde_json::json!({ "branch": report.branch, "cd": report.worktree }),
                );
            } else {
                super::resolve_review::open(&report);
            }
        }
        Some(ResolveCommand::Accept(arg)) => {
            let accepted = crate::resolution::accept(&branch(arg)?)?;
            if json {
                crate::output::emit_json_success("resolve", accepted);
            } else {
                super::resolve_report::print_accepted(&accepted);
            }
        }
        Some(ResolveCommand::Reject(arg)) => {
            let rejected = crate::resolution::reject(&branch(arg)?)?;
            if json {
                crate::output::emit_json_success("resolve", rejected);
            } else {
                super::resolve_report::print_rejected(&rejected);
            }
        }
    }
    Ok(())
}

/// The resolution of `branch`, as `--json` reports it.
fn report(branch: &str) -> Result<crate::resolution::Report, CommandError> {
    let state = crate::resolution::load(branch)?;
    Ok(crate::resolution::report(&state)?)
}

/// Like [`branch`], but outside a hidden worktree it also takes the only
/// resolution there is: looking at it changes nothing.
fn branch_or_only(arg: BranchArg) -> Result<String, CommandError> {
    branch(arg).or_else(|e| match crate::resolution::list()?.as_slice() {
        [only] => Ok(only.branch.clone()),
        _ => Err(e),
    })
}

/// The branch named, else the one whose hidden worktree we are in.
fn branch(arg: BranchArg) -> Result<String, CommandError> {
    if let Some(branch) = arg.branch {
        return Ok(branch);
    }
    let cwd = std::env::current_dir()
        .map_err(|e| format!("could not determine current directory: {e}"))?;
    if let Some(state) = crate::resolution::containing(&cwd)? {
        return Ok(state.branch);
    }
    let branches: Vec<String> = crate::resolution::list()?
        .into_iter()
        .map(|s| s.branch)
        .collect();
    if branches.is_empty() {
        return Err(CommandError::new(
            "there are no resolutions to review".to_string(),
            "no_pending_resolution",
        ));
    }
    Err(CommandError::with_data(
        format!(
            "name the branch, or run this in its hidden worktree; resolutions: {}",
            branches.join(", ")
        ),
        "branch_required",
        serde_json::json!({ "resolutions": branches }),
    ))
}
