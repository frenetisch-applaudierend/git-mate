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

Without a subcommand, lists the resolutions. Accept and reject take the branch, which
defaults to the resolution whose hidden worktree contains the current directory; run from
there, they move the shell to the branch's worktree (or the main worktree) first.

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
