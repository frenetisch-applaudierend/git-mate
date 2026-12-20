use super::update_push::{self, PushMode};
use super::update_report::{self as report, ParentBehind, Strategy, UpdateOutcome, commits};
use super::update_resolve::{self, ResolveMode};
use crate::git::{Base, BaseSource, Detection, Integration};

#[derive(clap::Args)]
#[command(
    about = "Bring branches up to date with the branch they are based on",
    long_about = "Bring branches up to date with the branch they are based on, by rebasing them onto it
(the default) or merging it in (--strategy=merge, or --merge for short).

Without arguments, updates the current branch. Name branches to update those instead, or
pass --all to update every local branch except the default branch.

A branch's base is read from the commit graph: a branch that contains commits of another
local branch which the default branch doesn't have is stacked on that branch; any other
branch is based on the default branch. If the branch it is stacked on has since been
merged into the default branch (also squash- or rebase-merged), the branch is rebased onto
the default branch and the parent's commits are dropped. If the graph can't tell which of
several branches is the base, the branch is skipped; pass --onto to name it.

Bases are detected before anything changes, and branches are updated after the branches
they are stacked on, so a whole stack moves along in one run.

A rebase or merge only goes through if it is conflict-free; otherwise the branch is left
as it was and listed under \"Needs attention\". Uncommitted changes in a branch's
worktree are stashed and reapplied. Branches that aren't checked out are updated without
touching any worktree (rebasing them needs Git 2.44 or newer).

When a named branch is stacked on a branch that is itself behind its own base, update
asks whether to update that branch first (and so on down the stack). Pass --stack to do
so without asking, or --no-stack to only update the named branches and report the base
as behind. Without a terminal to ask on, update refuses until one of them decides.

Pass --push to push every updated (or already up-to-date) branch afterwards. Branches go
where `git push` would push them (branch.<name>.pushRemote, else remote.pushDefault, else
the upstream); an already merged branch whose upstream was deleted is not pushed. A
fast-forward (or creating the remote branch) just happens; a branch whose rebase rewrote
commits that were already pushed needs a force-push, and --push asks before each one
(without a terminal, update refuses to run when a branch would need one, or with --sync
at all, until --push=ff, --push=force or --no-push decides). --push=ff never
force-pushes and lists such branches as needing one, and --push=force force-pushes
without asking. A force-push only goes through if the
remote branch is still where the last fetch saw it (--force-with-lease).

Pass --sync to run `git mate sync` first, bringing the base branches up to date with their
remotes.

Pass --resolve to hand a branch whose rebase or merge would conflict to a coding agent
(mate.llm.provider; only `claude`, or `custom` with mate.llm.command, for now). git-mate
starts the rebase or merge in a hidden worktree under .git/mate/resolve/ and the agent
finishes it there; it may amend or add commits and run the project's checks, but not
push. The branch itself is left as it was: the result waits for review with
`git mate resolve`, which accepts or rejects it; on a terminal, update shows each result's
commit table and asks right away ([a]ccept [d]iff [o]pen [l]ater [r]eject). Until then,
update and sync leave the branch and the branches stacked on it alone, and finish refuses
it. With --dry-run, no agent runs.

With --resolve=auto, update accepts the result itself, and goes on with the branches
stacked on it, unless something came up: a commit went missing that the base doesn't
already have, the agent failed or wrote no summary, or a branch, tag, the stash or a
remote branch (by a push) moved while the agent ran. git can't tell who moved a ref, so
other branch activity during the run, yours included, keeps the result pending for
review too.

Settings: mate.update.strategy (`rebase` or `merge`), mate.update.stack (`ask`, `true` or
`false`), mate.update.push (`false`, `ff`, `ask` or `force`), mate.update.sync (a
boolean) and mate.update.resolve (`false`, `review` or `auto`) set the defaults for the
flags above."
)]
pub struct UpdateArgs {
    #[arg(
        value_name = "BRANCH",
        conflicts_with = "all",
        help = "Branches to update [default: the current branch]",
        add = clap_complete::engine::ArgValueCompleter::new(crate::complete::branch_completer)
    )]
    pub branches: Vec<String>,
    #[arg(long, help = "Update every local branch except the default branch")]
    pub all: bool,
    #[arg(
        long,
        value_name = "BRANCH",
        conflicts_with = "all",
        help = "Use this branch as the base instead of detecting it (one branch only)",
        add = clap_complete::engine::ArgValueCompleter::new(crate::complete::branch_completer)
    )]
    pub onto: Option<String>,
    #[arg(
        long,
        value_enum,
        value_name = "STRATEGY",
        conflicts_with_all = ["rebase", "merge"],
        help = "How to bring in the base [default: mate.update.strategy, else rebase]"
    )]
    pub strategy: Option<Strategy>,
    #[arg(long, conflicts_with = "merge", help = "Short for --strategy=rebase")]
    pub rebase: bool,
    #[arg(long, help = "Short for --strategy=merge")]
    pub merge: bool,
    #[arg(
        long,
        conflicts_with = "no_stack",
        help = "Also update the branches a branch is stacked on when they are behind, without asking [default: mate.update.stack, else ask]"
    )]
    pub stack: bool,
    #[arg(
        long,
        help = "Only update the named branches, never the ones they are stacked on"
    )]
    pub no_stack: bool,
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "ask",
        conflicts_with = "no_push",
        help = "Push the branches afterwards; `ask` (the default) asks before a force-push, `ff` never force-pushes, `force` doesn't ask [default: mate.update.push, else no push]"
    )]
    pub push: Option<PushMode>,
    #[arg(long, help = "Don't push, even if mate.update.push is set")]
    pub no_push: bool,
    #[arg(
        long,
        conflicts_with = "no_sync",
        help = "Run `git mate sync` first [default: mate.update.sync, else false]"
    )]
    pub sync: bool,
    #[arg(long, help = "Don't sync first, even if mate.update.sync is set")]
    pub no_sync: bool,
    #[arg(
        long,
        value_enum,
        value_name = "MODE",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "review",
        conflicts_with = "no_resolve",
        help = "Have a coding agent resolve conflicts, for review with `git mate resolve`, or with `auto` accepted unless something came up (other branch activity during the run keeps it pending) [default: mate.update.resolve, else don't]"
    )]
    pub resolve: Option<ResolveMode>,
    #[arg(
        long,
        help = "Don't resolve conflicts, even if mate.update.resolve is set"
    )]
    pub no_resolve: bool,
    #[arg(long, help = "Preview what would be updated without changing anything")]
    pub dry_run: bool,
}

/// Whether to also update a branch's stacked parent when it is behind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StackMode {
    Ask,
    Always,
    Never,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateData {
    dry_run: bool,
    /// What `--sync` did first.
    #[serde(skip_serializing_if = "Option::is_none")]
    sync: Option<super::sync::SyncData>,
    branches: Vec<UpdateOutcome>,
}

/// A branch to update and its base, detected before anything changed.
#[derive(Clone)]
struct Plan {
    branch: String,
    detection: Result<Detection, String>,
    /// The branch it is stacked on is behind, but isn't being updated.
    parent_behind: Option<ParentBehind>,
}

/// The branches bases are detected among.
struct Branches<'a> {
    default: &'a str,
    local: &'a [String],
    /// Deleted by `--sync`, but possibly a merged parent.
    deleted: &'a [crate::git::DeletedBranch],
}

impl Branches<'_> {
    fn detect_base(&self, branch: &str) -> Result<Detection, String> {
        crate::git::detect_base(branch, self.default, self.local, self.deleted)
    }
}

/// Every local branch and the commit it is at.
fn local_branch_tips() -> Result<Vec<(String, String)>, String> {
    crate::git::list_local_branches_with_upstream()?
        .into_iter()
        .map(|(branch, _)| {
            let tip = crate::git::resolve_ref(&format!("refs/heads/{branch}"))?;
            Ok((branch, tip))
        })
        .collect()
}

pub fn run(args: UpdateArgs) -> Result<(), crate::output::CommandError> {
    let strategy = strategy(&args)?;
    let stack = stack_mode(&args)?;
    let push = push_mode(&args)?;
    let dry_run = args.dry_run;
    let sync_first = sync_enabled(&args)?;
    // Without an agent to hand conflicts to, fail before anything changes.
    let resolver = match update_resolve::mode(args.resolve, args.no_resolve)? {
        Some(mode) => Some(update_resolve::Resolver {
            mode,
            llm: crate::llm::Config::read()?,
        }),
        None => None,
    };
    // Without anybody to ask, `ask` needs the answer up front, before
    // anything changes. Which stacked parents are behind, and which branches
    // will need a force-push, is only known after a sync, so with a sync
    // first the push decision is required regardless, and the stack decision
    // whenever a branch to update is stacked at all.
    let must_decide = !dry_run && !super::confirm::can_ask();
    if must_decide && sync_first {
        if push == Some(PushMode::Ask) {
            return Err(push_decision_required(
                "push mode is ask and update syncs first, so whether a force-push will be needed isn't known yet".to_string(),
            ));
        }
        if stack == StackMode::Ask && !args.all && has_stacked_target(&args)? {
            return Err(stack_decision_required(
                "a branch to update is stacked on another branch, which may be behind after syncing".to_string(),
            ));
        }
    }

    // Sync may delete branches (whose remote is gone, e.g. after being
    // merged). Remember where they were, so a branch stacked on one that was
    // merged still drops its commits.
    let tips_before_sync = if sync_first {
        Some(local_branch_tips()?)
    } else {
        None
    };
    let sync = if tips_before_sync.is_some() {
        Some(super::sync::sync(super::sync::SyncArgs {
            dry_run,
            // Update is about to bring the branch up to date with its base.
            skip_behind_base: true,
            ..Default::default()
        })?)
    } else {
        None
    };

    let default_branch = crate::git::default_base_branch()?;
    let local_branches = crate::git::list_local_branches_with_upstream()?
        .into_iter()
        .map(|(branch, _)| branch)
        .collect::<Vec<_>>();
    let deleted: Vec<crate::git::DeletedBranch> = tips_before_sync
        .unwrap_or_default()
        .into_iter()
        .filter(|(name, _)| !local_branches.contains(name))
        .map(|(name, tip)| crate::git::DeletedBranch { name, tip })
        .collect();
    let branches = Branches {
        default: &default_branch,
        local: &local_branches,
        deleted: &deleted,
    };
    let targets = targets(&args, &default_branch, &local_branches)?;
    let onto = match &args.onto {
        Some(onto) => Some(onto_base(onto, &targets)?),
        None => None,
    };

    let mut plans = targets
        .into_iter()
        .map(|branch| {
            let detection = match &onto {
                Some(base) => Ok(Detection::Found(base.clone())),
                None => branches.detect_base(&branch),
            };
            Plan {
                branch,
                detection,
                parent_behind: None,
            }
        })
        .collect::<Vec<_>>();
    if !args.all {
        add_stacked_parents(&mut plans, stack, strategy, dry_run, &branches)?;
    }

    let worktrees = crate::git::list_worktrees()?;
    if must_decide && push == Some(PushMode::Ask) {
        // Predict, as --dry-run does, which branches would need a
        // force-push; only those need the decision.
        let predicted = execute(
            plans.clone(),
            &default_branch,
            strategy,
            &worktrees,
            Some(PushMode::Ff),
            resolver.as_ref(),
            true,
        );
        let force: Vec<&str> = predicted
            .iter()
            .filter(|outcome| outcome.push == Some("needs-force-push"))
            .map(|outcome| outcome.branch.as_str())
            .collect();
        if !force.is_empty() {
            return Err(push_decision_required(format!(
                "push mode is ask and {} would need a force-push",
                force.join(", ")
            ))
            .with_detail("needsForcePush", &force));
        }
    }
    let outcomes = execute(
        plans,
        &default_branch,
        strategy,
        &worktrees,
        push,
        resolver.as_ref(),
        dry_run,
    );

    if crate::output::json_mode() {
        crate::output::emit_json_success(
            "update",
            UpdateData {
                dry_run,
                sync,
                branches: outcomes,
            },
        );
    } else {
        report::print(&outcomes);
        if !dry_run && super::confirm::can_ask() {
            // The report just showed what the agent said; ask about each
            // resolution in turn.
            for resolution in outcomes
                .iter()
                .filter_map(|o| o.resolution.as_ref())
                .filter(|r| r.accepted.is_none())
            {
                eprintln!();
                super::resolve_review::review(resolution, super::resolve_review::Summary::Omit)?;
            }
        }
    }
    Ok(())
}

/// Update the planned branches, bases first, and push them if asked to.
fn execute(
    plans: Vec<Plan>,
    default_branch: &str,
    strategy: Strategy,
    worktrees: &[crate::git::WorktreeEntry],
    push: Option<PushMode>,
    resolver: Option<&update_resolve::Resolver>,
    dry_run: bool,
) -> Vec<UpdateOutcome> {
    // Branches this run moved (or, under --dry-run, would move), so a
    // dry run can tell what would happen to the branches stacked on them.
    let mut moved = std::collections::HashSet::new();
    // Branches whose resolution is under review (or would be), and those
    // stacked on them: none of them may move.
    let mut waiting = std::collections::HashSet::new();
    let mut outcomes = Vec::new();
    for plan in stack_order(plans, default_branch) {
        let mut outcome = UpdateOutcome::new(&plan.branch, strategy, dry_run);
        outcome.parent_behind = plan.parent_behind;
        let frozen = update_resolve::frozen(&plan.branch);
        let parent_waiting = match &plan.detection {
            Ok(Detection::Found(base)) => update_resolve::waiting_for(&base.branch, &waiting)
                .map(|w| w.then(|| base.branch.clone())),
            _ => Ok(None),
        };
        let mut outcome = match (frozen, parent_waiting, plan.detection) {
            (Err(e), _, _) | (_, Err(e), _) => outcome.failed(e),
            (Ok(Some((reason, hint))), _, _) => outcome.skipped(reason, hint),
            (_, Ok(Some(parent)), detection) => {
                if let Ok(Detection::Found(base)) = &detection {
                    outcome = outcome.with_base(base);
                }
                outcome.skipped(
                    format!("waiting for review of {parent}"),
                    Some(format!("git mate resolve show {parent}")),
                )
            }
            (_, _, Ok(Detection::Found(base))) => {
                let base_moved = moved.contains(&base.branch);
                update_branch(
                    &plan.branch,
                    &base,
                    strategy,
                    worktrees,
                    resolver,
                    dry_run,
                    base_moved,
                )
                .map(|mut updated| {
                    updated.parent_behind = outcome.parent_behind.take();
                    updated
                })
                .unwrap_or_else(|e| outcome.with_base(&base).failed(e))
            }
            (_, _, Ok(Detection::Ambiguous(candidates))) => outcome.skipped(
                format!(
                    "could not tell which branch it is based on: {}",
                    candidates.join(", ")
                ),
                Some(format!(
                    "git mate update {} --onto <{}>",
                    plan.branch,
                    candidates.join("|")
                )),
            ),
            (_, _, Err(e)) => outcome.failed(e),
        };
        // `--dry-run --resolve=auto` can't tell whether the agent's result
        // would be accepted; it reports the stack on it as if it were.
        let would_auto = outcome.action == "would-resolve"
            && resolver.is_some_and(|r| r.mode == ResolveMode::Auto);
        if matches!(outcome.action, "rebased" | "merged") || would_auto {
            moved.insert(outcome.branch.clone());
        } else if matches!(outcome.action, "resolved" | "would-resolve")
            || outcome
                .reason
                .as_deref()
                .is_some_and(|r| r.starts_with("waiting for review of "))
        {
            waiting.insert(outcome.branch.clone());
        }
        if let Some(mode) = push {
            update_push::push(&mut outcome, mode, dry_run);
        }
        outcomes.push(outcome);
    }
    outcomes
}

/// `--strategy`, `--rebase` and `--merge` win, then `mate.update.strategy`,
/// then rebase.
fn strategy(args: &UpdateArgs) -> Result<Strategy, String> {
    if let Some(strategy) = args.strategy {
        return Ok(strategy);
    }
    if args.rebase {
        return Ok(Strategy::Rebase);
    }
    if args.merge {
        return Ok(Strategy::Merge);
    }
    configured_strategy()
}

/// `mate.update.strategy`, else rebase.
pub(crate) fn configured_strategy() -> Result<Strategy, String> {
    match crate::git::config::read_string("mate.update.strategy").as_deref() {
        None => Ok(Strategy::Rebase),
        Some(value) => match value.to_ascii_lowercase().as_str() {
            "rebase" => Ok(Strategy::Rebase),
            "merge" => Ok(Strategy::Merge),
            _ => Err(format!(
                "invalid value for mate.update.strategy: {value:?}; expected \"rebase\" or \"merge\""
            )),
        },
    }
}

/// `--stack` and `--no-stack` win, then `mate.update.stack`, then ask.
fn stack_mode(args: &UpdateArgs) -> Result<StackMode, String> {
    if args.stack {
        return Ok(StackMode::Always);
    }
    if args.no_stack {
        return Ok(StackMode::Never);
    }
    let Some(value) = crate::git::config::read_string("mate.update.stack") else {
        return Ok(StackMode::Ask);
    };
    match value.to_ascii_lowercase().as_str() {
        "ask" => Ok(StackMode::Ask),
        "true" | "yes" | "on" | "1" => Ok(StackMode::Always),
        "false" | "no" | "off" | "0" => Ok(StackMode::Never),
        _ => Err(format!(
            "invalid value for mate.update.stack: {value:?}; expected \"ask\", \"true\" or \"false\""
        )),
    }
}

/// `--push[=<mode>]` and `--no-push` win, then `mate.update.push`, then no
/// push.
fn push_mode(args: &UpdateArgs) -> Result<Option<PushMode>, String> {
    if args.push.is_some() {
        return Ok(args.push);
    }
    if args.no_push {
        return Ok(None);
    }
    let Some(value) = crate::git::config::read_string("mate.update.push") else {
        return Ok(None);
    };
    match value.to_ascii_lowercase().as_str() {
        "false" | "no" | "off" | "0" => Ok(None),
        "ff" => Ok(Some(PushMode::Ff)),
        "ask" | "true" | "yes" | "on" | "1" => Ok(Some(PushMode::Ask)),
        "force" => Ok(Some(PushMode::Force)),
        _ => Err(format!(
            "invalid value for mate.update.push: {value:?}; expected \"false\", \"ff\", \"ask\" or \"force\""
        )),
    }
}

/// `--sync` and `--no-sync` win, then `mate.update.sync`, then no sync.
fn sync_enabled(args: &UpdateArgs) -> Result<bool, String> {
    if args.sync {
        return Ok(true);
    }
    if args.no_sync {
        return Ok(false);
    }
    Ok(crate::git::config::read_bool("mate.update.sync")?.unwrap_or(false))
}

/// Whether a branch to update is stacked on a branch that isn't updated
/// along with it, as things are now.
fn has_stacked_target(args: &UpdateArgs) -> Result<bool, String> {
    if args.onto.is_some() {
        return Ok(true);
    }
    let default_branch = crate::git::default_base_branch()?;
    let local_branches = crate::git::list_local_branches_with_upstream()?
        .into_iter()
        .map(|(branch, _)| branch)
        .collect::<Vec<_>>();
    let branches = Branches {
        default: &default_branch,
        local: &local_branches,
        deleted: &[],
    };
    let targets = targets(args, &default_branch, &local_branches)?;
    for target in &targets {
        if let Ok(Detection::Found(base)) = branches.detect_base(target)
            && base.source == BaseSource::Stacked
            && !targets.contains(&base.branch)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn push_decision_required(reason: String) -> crate::output::CommandError {
    crate::output::CommandError::decision_required(
        format!("{reason}; retry with --push=ff, --push=force or --no-push"),
        "mate.update.push",
        &["--push=ff", "--push=force", "--no-push"],
    )
}

fn stack_decision_required(reason: String) -> crate::output::CommandError {
    crate::output::CommandError::decision_required(
        format!(
            "{reason}; retry with --stack to update the branches it is stacked on too, or --no-stack to leave them"
        ),
        "mate.update.stack",
        &["--stack", "--no-stack"],
    )
}

/// For every planned branch stacked on branches of which one is behind its
/// own base, plan the branches down to that one too (asking first in `Ask`
/// mode, or refusing when nobody can answer), or else note on the planned
/// branch which base is behind.
fn add_stacked_parents(
    plans: &mut Vec<Plan>,
    stack: StackMode,
    strategy: Strategy,
    dry_run: bool,
    branches: &Branches,
) -> Result<(), crate::output::CommandError> {
    // Without anybody to ask: every branch whose parent is behind, to refuse
    // with all of them at once.
    let mut undecided = Vec::new();
    for i in 0..plans.len() {
        let (chain, behind) = stack_below(&plans[i], plans, strategy, branches)?;
        let Some(behind) = behind else {
            continue;
        };
        let include = match stack {
            StackMode::Always => true,
            StackMode::Never => false,
            StackMode::Ask if dry_run => false,
            StackMode::Ask if !super::confirm::can_ask() => {
                undecided.push((plans[i].branch.clone(), behind));
                continue;
            }
            StackMode::Ask => {
                let names: Vec<&str> = chain.iter().map(|p| p.branch.as_str()).collect();
                super::confirm::confirm(
                    &format!(
                        "{} is stacked on {}; {} is {} behind {}. Update {} first?",
                        plans[i].branch,
                        names.join(" ← "),
                        behind.branch,
                        commits(behind.behind),
                        behind.base,
                        names.join(" and ")
                    ),
                    true,
                ) == Some(true)
            }
        };
        if include {
            plans.extend(chain);
        } else {
            plans[i].parent_behind = Some(behind);
        }
    }
    if undecided.is_empty() {
        return Ok(());
    }
    let described: Vec<String> = undecided
        .iter()
        .map(|(branch, behind)| {
            format!(
                "{branch} is stacked on {}, which is behind {}",
                behind.branch, behind.base
            )
        })
        .collect();
    let details: Vec<serde_json::Value> = undecided
        .iter()
        .map(|(branch, behind)| serde_json::json!({ "branch": branch, "parentBehind": behind }))
        .collect();
    Err(stack_decision_required(described.join("; ")).with_detail("branches", details))
}

/// The branches `plan`'s branch is stacked on, nearest first, down to the
/// deepest one that is behind its own base (and which one that is), leaving
/// out branches already planned. Empty if none is behind.
fn stack_below(
    plan: &Plan,
    plans: &[Plan],
    strategy: Strategy,
    branches: &Branches,
) -> Result<(Vec<Plan>, Option<ParentBehind>), String> {
    let mut chain = Vec::new();
    let mut deepest_behind = None;
    let mut detection = match &plan.detection {
        Ok(Detection::Found(base)) => Some(base.clone()),
        _ => None,
    };
    while let Some(base) = detection.take() {
        if base.source != BaseSource::Stacked
            || plans.iter().any(|p| p.branch == base.branch)
            || chain.iter().any(|p: &Plan| p.branch == base.branch)
        {
            break;
        }
        let parent = base.branch;
        let Ok(Detection::Found(parent_base)) = branches.detect_base(&parent) else {
            break;
        };
        if let Some(behind) =
            crate::git::behind(&parent, &parent_base, strategy == Strategy::Rebase)?
        {
            deepest_behind = Some((
                chain.len() + 1,
                ParentBehind {
                    branch: parent.clone(),
                    base: parent_base.branch.clone(),
                    behind,
                },
            ));
        }
        chain.push(Plan {
            branch: parent,
            detection: Ok(Detection::Found(parent_base.clone())),
            parent_behind: None,
        });
        detection = Some(parent_base);
    }
    Ok(match deepest_behind {
        Some((len, behind)) => {
            chain.truncate(len);
            (chain, Some(behind))
        }
        None => (Vec::new(), None),
    })
}

/// The branches to update, validated.
fn targets(
    args: &UpdateArgs,
    default_branch: &str,
    local_branches: &[String],
) -> Result<Vec<String>, String> {
    if args.all {
        return Ok(local_branches
            .iter()
            .filter(|b| b.as_str() != default_branch)
            .cloned()
            .collect());
    }
    let targets = if args.branches.is_empty() {
        let current = crate::git::current_branch()?;
        if current == "HEAD" {
            return Err("not on a branch (detached HEAD); name the branch to update".to_string());
        }
        vec![current]
    } else {
        let mut targets: Vec<String> = Vec::new();
        for branch in &args.branches {
            if !targets.contains(branch) {
                targets.push(branch.clone());
            }
        }
        targets
    };
    for branch in &targets {
        if !local_branches.contains(branch) {
            return Err(format!("no local branch named '{branch}'"));
        }
        if branch == default_branch {
            return Err(format!(
                "'{branch}' is the default branch; it has no base to update from"
            ));
        }
    }
    Ok(targets)
}

/// The base given with `--onto`, for the single branch it applies to.
fn onto_base(onto: &str, targets: &[String]) -> Result<Base, String> {
    let [target] = targets else {
        return Err("--onto needs exactly one branch to update".to_string());
    };
    if onto == target {
        return Err(format!("cannot update '{target}' onto itself"));
    }
    let is_branch = crate::git::commit_exists(&format!("refs/heads/{onto}"))
        || crate::git::commit_exists(&format!("refs/remotes/{onto}"));
    if !is_branch {
        return Err(format!("--onto: no branch named '{onto}'"));
    }
    Ok(Base {
        branch: onto.to_string(),
        source: BaseSource::Onto,
        boundary: crate::git::resolve_ref(&crate::git::branch_ref(onto))?,
        merged_parent: None,
    })
}

/// Order plans so that a branch comes after the branch it is stacked on,
/// keeping the given order otherwise. Branches whose bases form a cycle
/// can't be ordered (nor updated): their base is reported as ambiguous.
fn stack_order(mut plans: Vec<Plan>, default_branch: &str) -> Vec<Plan> {
    let base_of = |plan: &Plan| match &plan.detection {
        Ok(Detection::Found(base)) => Some(base.branch.clone()),
        _ => None,
    };
    let mut ordered = Vec::with_capacity(plans.len());
    while !plans.is_empty() {
        let pending: Vec<String> = plans.iter().map(|p| p.branch.clone()).collect();
        match plans
            .iter()
            .position(|p| base_of(p).is_none_or(|base| !pending.contains(&base)))
        {
            Some(ready) => ordered.push(plans.remove(ready)),
            None => {
                // Every pending branch waits for another: follow the bases
                // from the first one until they come round. None of the
                // branches in that cycle has a trustworthy base, so each is
                // reported as ambiguous between the others and the default.
                let mut seen = vec![plans[0].branch.clone()];
                let mut at = 0;
                loop {
                    let base = base_of(&plans[at]).expect("pending plans have a base");
                    if let Some(start) = seen.iter().position(|b| *b == base) {
                        let cycle = seen.split_off(start);
                        for member in &cycle {
                            let mut others: Vec<String> =
                                cycle.iter().filter(|b| *b != member).cloned().collect();
                            others.push(default_branch.to_string());
                            let index = plans.iter().position(|p| p.branch == *member).unwrap();
                            plans[index].detection = Ok(Detection::Ambiguous(others));
                        }
                        break;
                    }
                    at = plans.iter().position(|p| p.branch == base).unwrap();
                    seen.push(base);
                }
            }
        }
    }
    ordered
}

fn update_branch(
    branch: &str,
    base: &Base,
    strategy: Strategy,
    worktrees: &[crate::git::WorktreeEntry],
    resolver: Option<&update_resolve::Resolver>,
    dry_run: bool,
    base_moved: bool,
) -> Result<UpdateOutcome, String> {
    let tip = crate::git::resolve_ref(&format!("refs/heads/{branch}"))?;
    let outcome = UpdateOutcome {
        old_tip: Some(tip.clone()),
        ..UpdateOutcome::new(branch, strategy, dry_run).with_base(base)
    };
    let base_ref = crate::git::branch_ref(&base.branch);
    let base_tip = crate::git::resolve_ref(&base_ref)?;

    let worktree = worktree_of(branch, worktrees)?;
    if let Some(path) = &worktree
        && let Some(operation) = crate::git::operation_in_progress(path)
    {
        return Ok(outcome.skipped(
            format!("a {operation} is in progress in its worktree"),
            Some(format!("finish or abort it in {path}")),
        ));
    }

    let verb = match strategy {
        Strategy::Rebase => "rebased",
        Strategy::Merge => "merged",
    };
    if dry_run && base_moved {
        // The base would have moved by now; what it would look like, and so
        // whether this would conflict, can't be known without moving it.
        let mut outcome = outcome;
        outcome.action = verb;
        return Ok(outcome);
    }

    let behind = crate::git::behind(branch, base, strategy == Strategy::Rebase)?;
    let mut outcome = UpdateOutcome {
        behind: Some(behind.unwrap_or(0)),
        ..outcome
    };
    if behind.is_none() {
        outcome.action = "up-to-date";
        return Ok(outcome);
    }

    let stash_before = crate::git::resolve_ref("refs/stash").ok();
    let integration = match strategy {
        Strategy::Rebase => crate::git::rebase_branch(
            &crate::git::Rebase {
                branch,
                onto: &base_tip,
                boundary: &base.boundary,
                worktree: worktree.as_deref(),
                autostash: true,
                reflog: &format!("git-mate update: rebase onto {}", base.branch),
            },
            dry_run,
        )?,
        Strategy::Merge => crate::git::merge_into_branch(
            &crate::git::Merge {
                branch,
                theirs: &base_ref,
                worktree: worktree.as_deref(),
                autostash: true,
                message: &format!("Merge branch '{}' into {branch}", base.branch),
                reflog: &format!("git-mate update: merge {}", base.branch),
            },
            dry_run,
        )?,
    };

    Ok(match integration {
        Integration::Clean => {
            outcome.action = verb;
            outcome.stash_kept =
                worktree.is_some() && crate::git::resolve_ref("refs/stash").ok() != stash_before;
            outcome
        }
        Integration::Conflict => {
            let (reason, hint) = match strategy {
                Strategy::Rebase => (
                    format!("rebasing onto {} would conflict", base.branch),
                    rebase_command(branch, base, worktree.as_deref()),
                ),
                Strategy::Merge => (
                    format!("merging {} would conflict", base.branch),
                    match git_in(worktree.as_deref()) {
                        Some(git) => format!("{git} merge {}", base.branch),
                        None => format!("git checkout {branch} && git merge {}", base.branch),
                    },
                ),
            };
            match resolver {
                Some(_) if dry_run => {
                    outcome.action = "would-resolve";
                    outcome.reason = Some(reason);
                    outcome
                }
                Some(resolver) => update_resolve::resolve(
                    outcome,
                    update_resolve::Conflict {
                        branch,
                        base,
                        base_ref: &base_ref,
                        base_tip: &base_tip,
                        old_tip: &tip,
                        strategy,
                        worktree: worktree.as_deref(),
                        reason,
                        hint,
                    },
                    resolver,
                ),
                None => outcome.skipped(reason, Some(hint)),
            }
        }
        Integration::Unavailable(e) => outcome.skipped(
            format!("could not rebase: {e}"),
            Some(rebase_command(branch, base, worktree.as_deref())),
        ),
    })
}

/// The `git rebase` that does what update could not, run in `worktree` if
/// the branch is checked out there.
fn rebase_command(branch: &str, base: &Base, worktree: Option<&str>) -> String {
    let boundary_is_base = crate::git::resolve_ref(&crate::git::branch_ref(&base.branch))
        .is_ok_and(|tip| tip == base.boundary);
    let (git, branch) = match git_in(worktree) {
        Some(git) => (git, String::new()),
        None => ("git".to_string(), format!(" {branch}")),
    };
    if boundary_is_base {
        format!("{git} rebase {}{branch}", base.branch)
    } else {
        let short = &base.boundary[..base.boundary.len().min(12)];
        format!("{git} rebase --onto {} {short}{branch}", base.branch)
    }
}

/// How to run git on a branch checked out in `worktree`: there, since it
/// can't be checked out anywhere else. `None` if it isn't checked out.
fn git_in(worktree: Option<&str>) -> Option<String> {
    let path = worktree?;
    let canonical = |p: &std::path::Path| std::fs::canonicalize(p).ok();
    let here = crate::git::current_worktree_root().ok();
    if here.is_some_and(|here| canonical(&here) == canonical(std::path::Path::new(path))) {
        Some("git".to_string())
    } else {
        Some(format!("git -C {}", shell_quote(path)))
    }
}

/// `arg`, quoted for a POSIX shell if it needs to be.
fn shell_quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+:,=@%".contains(c));
    if plain {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// The worktree `branch` is checked out in, or being rebased in.
fn worktree_of(
    branch: &str,
    worktrees: &[crate::git::WorktreeEntry],
) -> Result<Option<String>, String> {
    crate::git::worktree_of_branch(branch, worktrees)
        .map(|wt| {
            wt.path
                .to_str()
                .map(str::to_string)
                .ok_or_else(|| "worktree path is not valid UTF-8".to_string())
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(branch: &str, base: &str) -> Plan {
        Plan {
            branch: branch.to_string(),
            detection: Ok(Detection::Found(Base {
                branch: base.to_string(),
                source: BaseSource::Stacked,
                boundary: String::new(),
                merged_parent: None,
            })),
            parent_behind: None,
        }
    }

    fn summary(plans: &[Plan]) -> Vec<(String, String)> {
        plans
            .iter()
            .map(|p| {
                let base = match &p.detection {
                    Ok(Detection::Found(base)) => base.branch.clone(),
                    Ok(Detection::Ambiguous(names)) => format!("?{}", names.join(",")),
                    Err(e) => format!("!{e}"),
                };
                (p.branch.clone(), base)
            })
            .collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn stack_order_puts_parents_first() {
        let ordered = stack_order(
            vec![plan("c", "b"), plan("b", "a"), plan("a", "main")],
            "main",
        );
        assert_eq!(
            summary(&ordered),
            pairs(&[("a", "main"), ("b", "a"), ("c", "b")])
        );
    }

    #[test]
    fn stack_order_reports_a_cycle_as_ambiguous() {
        let ordered = stack_order(vec![plan("x", "a"), plan("a", "b"), plan("b", "a")], "main");
        assert_eq!(
            summary(&ordered),
            pairs(&[("a", "?b,main"), ("x", "a"), ("b", "?a,main")])
        );
    }
}
