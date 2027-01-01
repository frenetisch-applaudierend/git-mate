# Using git-mate

`git mate` is a git extension that manages branches and their worktrees. Use it to create,
switch, relocate, finish, sync and update branches. Use plain git for everything that
stays on one branch: status, diff, log, add, commit, stash, push of the current branch.

## Rules

- **Always pass `--json`.** Every command then prints exactly one JSON document on stdout:
  `{"ok": true, "command": "...", "schemaVersion": 1, "data": {...}}`, or on failure
  `{"ok": false, ..., "error": {"message": "...", "code": "..."}}` (sometimes with `data`
  describing what did happen). Human-readable text goes to stderr; don't parse it.
- **Decide from `error.code`, not the message.** The ones that need a decision:
  - `uncommitted_changes`: `data.retryWith` lists the flags that resolve it (e.g.
    `--take-changes` brings the changes along, `--start-fresh` leaves them in
    `data.path`). Ask the user which one, then retry with it. Empty `retryWith`: the user
    has to commit or stash in `data.path` first. `--force` (from `finish`) discards them:
    only with the user's explicit consent.
  - `unpushed_commits`: `finish` would delete commits that are on no remote and whose
    changes aren't in the remote's default branch as of the last fetch (squash merges are
    recognized). If the pull request was merged since, `git fetch` and retry; otherwise ask
    before retrying with `--force`.
  - `branch_exists`, `branch_not_found`, `invalid_branch_name`, `default_branch`,
    `finish_current_branch`: report and ask; don't guess another name.
  - `pull_request_branch_not_found`: the pull request comes from a fork (or its branch
    was deleted); git-mate can't check it out. Tell the user. The other pull request
    errors (`invalid_pull_request_url`, `remote_not_found`, `pull_request_not_found`,
    `ambiguous_pull_request_branch`): report and ask.
  - `decision_required`: a setting of the user's (`data.setting`) is `ask`, and you can't
    be asked. Nothing changed. Ask the user, then retry with one of `data.retryWith`.
  - `stash_reapply_failed`: the command succeeded, but the carried-over changes are still
    in the stash. Tell the user.
  - `resolution_pending`: the branch has a conflict resolution waiting for review (see
    `resolve` below). Tell the user. Don't reject it to get it out of the way.
- **git-mate never prompts you.** With `--json` (or without a terminal) every question is
  answered by flags or left undecided and reported. Choose flags deliberately.
- **Directory changes don't reach your shell.** The user's shell integration moves *them*
  into the right worktree; your shell has no such integration. After `new`, `checkout` or
  `finish`, read `data.path` and `cd` there yourself before touching files. Otherwise you
  keep working in the old worktree.
- **Don't manage these worktrees with plain git.** No `git worktree add/remove`, no
  `git branch -d/-D` on branches git-mate created; git-mate places worktrees under
  `mate.worktreeRoot` and cleans them up itself.
- **Leave Claude Code's own worktrees alone** (`.claude/worktrees/`). git-mate is for the
  user's branches.
- **Don't repair failures with raw git.** If a command fails or leaves a branch under
  "needs attention", report `error.message` / the branch's `reason` to the user. Don't
  `reset --hard`, force-remove worktrees or force-push on your own.

## Which command

| The user wants to… | Command |
|---|---|
| know which branches exist, where they are checked out and their state | `git mate overview --json` |
| start work on a new branch | `git mate new <branch> --json` |
| switch to an existing (local or remote) branch | `git mate checkout <branch> --json` |
| check out the branch of a GitHub pull request | `git mate checkout <pull-request-url> --json` |
| move a branch into / out of a linked worktree | `git mate checkout [<branch>] -w` / `-m` |
| bring all local branches up to date with the remote | `git mate sync --json` |
| rebase a branch (or a stack) onto the branch it is based on | `git mate update --json` |
| drop a branch they are done with | `git mate finish [<branch>] --json` |
| review, accept or reject a conflict resolution an agent made | `git mate resolve show [<branch>] --json`, then `accept` / `reject` |

## Commands

### `overview`

Read-only, no fetch. Run it first to orient yourself: it tells you where a branch is
checked out (`path`), whether that worktree is `dirty` or mid-`operation` (rebase, merge),
and its `upstream.state` (`up-to-date`, `ahead`, `behind`, `diverged`, `gone`). Use it to
check before acting: a dirty worktree or a branch ahead of its upstream is exactly what
makes `finish` or `checkout -w` refuse. Counts are as of the last fetch.

### `new <branch>`

Creates the branch from the default branch (fetching first) and switches to it.

- `-w` puts it in a linked worktree, `-m` in the main worktree; without either, the user's
  `mate.defaultBranchMode` decides. Prefer omitting both unless the user said which.
- `--from <ref>` picks another starting point; `--from .` branches off the current HEAD.
- Uncommitted changes in the current worktree follow along when starting from its branch.
  If the starting point has uncommitted changes in *another* worktree, the command fails
  until you pass `--take-changes` (bring them) or `--start-fresh` (leave them). Ask the
  user which one if it isn't obvious.
- Ignored config files (`.env.local` and similar) are copied into the new worktree
  (`data.copiedConfigFiles`); `--no-copy-config` skips that.
- Result: `data.branch`, `data.path`, `data.worktree` (`main`/`linked`). `cd` to
  `data.path`.

### `checkout <branch | pull-request-url>` (alias `co`)

Switches to an existing branch, fetching if it isn't known locally. If it is already
checked out somewhere, it just reports that worktree (`data.action: "navigated"`).
Given a GitHub pull request URL, it checks out the pull request's branch (not for pull
requests from forks); `data.branch` is the branch, `data.pullRequest` the pull request.

- `-w` / `-m` make sure it ends up in a linked / the main worktree, moving it if needed.
  Without a branch name they relocate the current branch with its uncommitted changes.
- `--take-changes` / `--start-fresh` as for `new`, when moving a branch out of another
  worktree that has uncommitted changes.
- `--finish` also finishes the branch you were on (not the default branch) after the
  checkout, reported in `data.finished` like `finish`'s result. It fails before checking
  anything out with `unpushed_commits` or `uncommitted_changes` (no `--force` here; run
  `finish` separately if the user agrees), or `finish_current_branch` when checking out
  the current branch. Only use it when the user is done with the current branch.
- The user may have set `mate.checkout.finish`, which finishes the current branch on
  every checkout (`true`) or needs a decision (`ask`, `decision_required`). When they
  want to keep it, pass `--no-finish`; a refusal above then lists `--no-finish` in
  `retryWith`. Ask before retrying with it.
- Result: `data.path`, `data.action` (`navigated`, `switched`, `created`, `moved`),
  `data.stashed`. `cd` to `data.path`.

### `sync`

Fetches and prunes all remotes, fast-forwards every local branch, resolves branches that
diverged from their upstream (merge by default; `--diverged=rebase` or `--diverged=skip`),
and finds local branches whose remote was deleted.

- `--dry-run` previews without changing anything. Use it first when the user only asked
  what sync would do.
- Branches whose remote is gone are only reported (`action: "deletion-candidate"`, with
  `detail`, `recommended` and `unpushedCommits`). Show them to the user and let them decide
  per branch, then apply exactly that: `--delete <branch>` deletes it, `--keep <branch>`
  keeps it and stops tracking the deleted remote (both repeatable); unnamed ones stay
  candidates. `--apply-recommended` applies the recommendation to every branch not named.
  Deleting a branch with `unpushedCommits` loses those commits: say so before deleting.
  `--delete-pruned` deletes all except ones that may hold unique work; only use it when
  the user asked for it.
- Branches without upstream (never pushed) are reported as `action: "no-upstream"` with
  `detail`, `recommended` and `choices` (`push`, `delete`, `keep`, `later`). Show them to the
  user and apply their pick: `--push <branch>` pushes it and sets its upstream,
  `--delete <branch>` deletes it, `--keep <branch>` keeps it local and stops sync from
  asking. Pushing publishes the branch: only push when the user asked for it. One with
  `reason: "kept local"` was already decided; leave it alone.
- Names in `data.ignoredDecisions` weren't up for a decision and were left alone.
- Result: `data.branches[]` (`branch`, `action`, `reason`); report every branch with a
  `reason`. `data.currentBranch.behindBase` means the current branch is behind the branch
  it is based on; suggest `git mate update`.

### `update [<branch>...]`

Rebases branches onto the branch they are based on (the default branch, or the branch
they are stacked on; detected from the commit graph). Conflict-free or not at all.

- No arguments: the current branch. `--all`: every branch, stacks in order.
- `--merge` merges the base in instead of rebasing. `--onto <branch>` overrides the base.
- `--dry-run` previews.
- Fetches the branches it updates and their bases first, and fast-forwards those that are
  behind their remote; no need to `sync` before. `--no-fetch` skips that (offline);
  `--fetch` fetches even if the user set `mate.update.fetch` to `false`.
  `data.bases` lists bases that differed from their remote: tell the user about
  `diverged` ones, since the local base was used without the remote's commits.
- A branch whose remote has commits it never had is `skipped`; `hint` is the `git pull`
  that brings them in. Run update again afterwards.
- Stacks: by default (`mate.update.stack` unset or `ask`) update refuses with
  `decision_required` when a branch you update is stacked on a branch that is behind its
  own base. Decide up front instead of
  waiting for the refusal: pass `--stack` to update the branches below it too (the user
  asked to update the stack, or wants the branch fully up to date with the default
  branch), or `--no-stack` to update only the named branches (the user asked for just
  this branch); a parent left behind is then reported as `parentBehind`. If it isn't
  clear which, just run it: the refusal changes nothing, and `data.branches` lists each
  branch with the `parentBehind` it is stacked on. Show that to the user and retry with
  their choice. (`--dry-run` shows the same without refusing.)
- `--push` (same as `--push=ask`) pushes afterwards, asking before a force-push. Without
  a terminal, a run where a branch would need a force-push
  refuses with `decision_required`; `data.needsForcePush` lists those branches. The same
  holds when the user set `mate.update.push` to `ask` or `true`. `--push=ff` pushes only
  fast-forwards and reports a rebased, already pushed branch as
  `push: "needs-force-push"`. `--push=force` force-pushes (with lease); only use it when
  the user asked for a force-push. Ask the user: `--push=force` force-pushes
  them, `--push=ff` pushes the rest and leaves them, `--no-push` pushes nothing.
- Result: `data` lists one entry per branch: `branch`, `action` (`rebased`, `merged`,
  `up-to-date`, `skipped`, `failed`, `resolved`, `would-resolve` with `--dry-run`), `base`, `reason`/`hint` when skipped or
  failed, `stashKept: true` when uncommitted changes could not be reapplied and remain in
  the stash (tell the user).
- Conflicts: a branch whose rebase or merge would conflict is `skipped` (`reason` says so)
  and left as it was. `hint` is the git command that does it by hand. **Resolve conflicts
  yourself by default**: run that command in the branch's worktree, resolve the conflicts,
  run the project's checks, and continue the rebase or merge. You know the task and can
  ask the user; another agent doesn't. Don't pass `--resolve`, which hands conflicts to a
  separate coding agent, unless the user asks for it.
- The user may have set `mate.update.resolve` (`review` or `auto`). Then update hands
  conflicts to that agent itself; pass `--no-resolve` to resolve them yourself instead.
  With `auto`, the user has chosen to have clean results accepted without asking. Such a
  branch comes back as `action: "resolved"`, with `data.branches[].resolution` (see
  `resolve`); check `resolution.status`, since a `failed` one is `resolved` too. The
  branch itself is unchanged until the result is accepted. `resolution.accepted: "auto"` means `--resolve=auto`
  already accepted it (`action` is then `rebased` or `merged`). Branches stacked on a
  pending one are skipped until it is accepted. `llm_not_configured`: `--resolve` was
  asked for but no agent is set up. Tell the user.

### `finish [<branch>]`

Deletes a branch the user is done with: removes its linked worktree, or switches the main
worktree to the default branch, then deletes the local branch.

- Refuses when the branch has unpushed commits (`unpushed_commits`; not if their changes
  already landed in the remote's default branch, e.g. by a squash merge) or its linked
  worktree has uncommitted changes (`uncommitted_changes`). `--force` discards both.
  Never pass `--force` without the user's explicit consent.
- `data.path` is the worktree the branch was in. If it was linked, it no longer exists:
  if you were inside it, `cd` to `data.mainWorktree`.
- `--all` finishes every worktree: each linked worktree's branch (and detached linked
  worktrees), then switches the main worktree to the default branch. Only when the user
  asks to clean up everything. It is best effort: worktrees that fail a check are listed
  in `data.skipped` (each with `code`, `message`, `retryWith`) and the rest in
  `data.finished`; the command still succeeds, so report what was skipped.
- `--dry-run` runs the checks and reports the same result without changing anything
  (`data.dryRun: true`); use it to show the user what `--all` would do before doing it.

### `resolve [show | open | accept | reject] [<branch>]`

Reviews the conflict resolutions that `update --resolve` left pending. The agent worked
in a hidden worktree (`resolution.worktree`, under `.git/mate/resolve/`); the branch
itself is unchanged until the resolution is accepted.

- `git mate resolve --json` lists them (`data.resolutions`, each with `branch` and
  `status`: `pending` can be accepted, `failed` can't as it is, `running` means the agent
  is still at work, `orphaned` means it runs on without git-mate).
- `show <branch> --json` is what to review:
  - `summary`: what the agent says it did
  - `warnings` and `failures`: each `code` and `message`
  - `commits`: each with `status` (`clean`, `resolved`, `modified`, `added`, `dropped`,
    `upstream`) and `patch`. For `resolved` and `modified` commits, `patch` is the diff from
    what git makes of the original commit to the result, so it shows exactly what the
    agent decided.
  - Check every `resolved`, `modified`, `added` and `dropped` commit. Then tell the user what
    you found.
- **Accepting is the user's call.** Only run `accept <branch>` when the user agreed (or
  asked you to review and accept if it is fine). It moves the branch and updates the
  worktree the branch is checked out in. It refuses with `branch_moved` (the branch moved
  since; nothing changed unless `data.stashKept`), `resolution_failed` (`data.failures`),
  `resolution_running`, or `operation_in_progress` (the user is rebasing or merging the
  branch in its worktree).
  Report those; don't work around them. After an accept, `data.skippedChildren` lists the
  stacked branches to update next (`git mate update <branch> --json`).
- To fix the result before accepting, edit and commit in `resolution.worktree` (`open`
  only prints that path as `data.cd` for you). Don't push from there, and don't remove
  that worktree with git.
- `reject <branch>` throws the result away, leaving the branch as it was. Only on the
  user's request, or for an `orphaned` one the user wants gone.
