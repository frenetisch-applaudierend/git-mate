# git-mate

A Git CLI extension for my personal workflow around git worktrees.

Built for Bash/Zsh in Linux. Likely works on macOS too. Windows/Powershell is not supported, WSL should work fine though.

## Commands

**Note:** Some commands automatically `cd` into a different directory. This is only supported if you configure shell integration.

**Signing in:** git-mate uses git's own credentials and never asks for a username or password. If a remote's sign-in is missing or expired, the command fails and says so; for GitHub over HTTPS, `gh auth login` fixes it.

### `git mate new <branch>`

Creates a new branch from the default branch (e.g. `main`) and switches to it.

By default this operates in the main worktree. Set `mate.defaultBranchMode = linked` if you want
`git mate new` and `git mate co` to create linked worktrees by default. Use explicit override flags to force
either mode for a single invocation. Optionally, you may specify a different parent ref.

The default branch always stays in the main worktree, even when linked mode is configured.

Fetches from `origin` before branching by default. Use `--no-fetch` to skip, or set `mate.new.fetch = false` in git config to skip permanently.
The fetch is skipped automatically when starting from the current HEAD or a local branch, since it could not change the starting point.

`--from .` starts from the current HEAD: the branch you are on, or the commit when HEAD is detached.
Set `mate.new.from` to change the starting point used when `--from` is omitted (`default`, `current`, or any ref).

Uncommitted changes (tracked and untracked) follow you when you start from the branch checked out in
your current worktree: they move into the new branch and the current worktree is left clean. If the
starting point is checked out in *another* worktree with uncommitted changes, `git mate new` fails
unless you choose explicitly:

- `--take-changes` brings those changes into the new branch (they are stashed in the source worktree and
  reapplied in the destination; if reapplying fails, the stash entry is kept)
- `--start-fresh` starts from the committed state and leaves uncommitted changes where they are

Set `mate.new.changes` to `take` or `startFresh` to make either choice the default (`auto`, the default,
is the behavior described above), or to `ask` to be asked whenever the starting point has uncommitted
changes, even in your current worktree. The flags override the config.

Ignored local config files (such as `.env.local`) are copied from the starting point's worktree into the
new branch's worktree, whichever option you choose. Use `--no-copy-config` (or set
`mate.new.copyConfig = false`) to skip this; `--copy-config` overrides the config. When the starting
point is not checked out in any worktree, nothing is transferred.

With `--json`, `git mate new` prints a single JSON document on stdout describing the new branch
(`branch`, `from`, `worktree`, `path`, `fetched`, `upstream`, `carriedFrom`, `copiedConfigFiles`).

```bash
git mate new feature/login          # checkout in main worktree
git mate new feature/login -w       # same as --linked-worktree
git mate new feature/login -m --from v2.1.0  # same as --main-worktree
git mate new feature/login --no-fetch        # skip fetch
git mate new feature/login -w --from .       # branch off the current branch, taking your changes along
git mate new feature/login -w --start-fresh  # leave uncommitted changes behind
```

### `git mate checkout <branch | pull-request-url>` (alias: `co`)

Checks out an existing branch — local or remote. If the branch is not known locally (neither as a
local branch nor as a remote-tracking branch), the remotes are fetched first, so a branch someone just
pushed can be checked out right away.

Given the URL of a GitHub pull request (`https://github.com/<owner>/<repo>/pull/<number>`, with or
without a trailing `/files`, `/commits`, ...), it checks out the branch the pull request was opened
from. The remote pointing to that repository is asked which of its branches is at the pull request's
head and fetched if its copy is missing or behind; nothing but git is needed, and GitHub Enterprise
hosts work too. Pull requests opened from a fork are not supported: their branch is not on the
remote, which is also what happens when a pull request's branch has been deleted.

Without `-m` or `-w`, this follows `mate.defaultBranchMode` for branches that are not checked out yet.
If the branch is already checked out in any worktree, it navigates there instead. The default branch
still implies `-m`, regardless of `mate.defaultBranchMode`.

Use `-m` or `-w` to make the destination explicit:

- `-m` ensures the branch ends up in the main worktree
- `-w` ensures the branch ends up in a linked worktree

When `-m` or `-w` relocates a branch out of the worktree you are in, its uncommitted changes (tracked
and untracked) come along: they are stashed in the source worktree and reapplied in the destination. If
reapplying fails, the stash entry is kept. If the branch is relocated out of *another* worktree with
uncommitted changes, `git mate checkout` fails unless you choose explicitly:

- `--take-changes` brings those changes along
- `--start-fresh` leaves them in the main worktree, which switches to the default branch (only when
  moving out of the main worktree; a linked worktree is removed, so its changes cannot stay behind)

Ignored local config files (such as `.env.local`) are copied into the destination either way, without
overwriting files that already exist there.

The default branch is only allowed in the main worktree, so `-w` rejects it.

`--finish` finishes the branch you were on once the checkout succeeded, as `git mate finish` would,
unless it is the default branch. It checks first that finishing it loses nothing (no unpushed commits,
no uncommitted changes in its linked worktree) and otherwise fails before checking anything out.
Set `mate.checkout.finish = true` to make this the default; `--no-finish` then keeps the branch. With
`mate.checkout.finish = ask`, `checkout` asks whether to finish the branch you are leaving.

With `--json`, `git mate checkout` prints a single JSON document on stdout describing the result
(`branch`, `worktree`, `path`, `action` — `navigated`, `switched`, `created` or `moved` — `stashed`
and `fetched`, plus `pullRequest` with `number`, `url` and `remote` when given a pull request URL, and
`finished`, shaped like the output of `git mate finish`, when `--finish` finished a branch).

```bash
git mate checkout feature/login                    # follow default placement, or jump to where it's already checked out
git mate co feature/login                          # same, using the alias
git mate checkout -w                               # move the current branch and its uncommitted changes into a linked worktree
git mate checkout -m                               # move the current branch and its uncommitted changes into the main worktree
git mate checkout feature/login -w                 # ensure the branch is in a linked worktree
git mate checkout feature/login -m                 # ensure the branch is in the main worktree
git mate checkout feature/login -m --take-changes  # bring changes along from a linked worktree you're not in
git mate checkout feature/login -w --start-fresh   # leave uncommitted changes in the main worktree
git mate checkout https://github.com/acme/widget/pull/123     # check out the branch of a pull request
git mate checkout https://github.com/acme/widget/pull/123 -w  # ... in a linked worktree
git mate checkout main --finish                    # go back to the default branch and finish the one you were on
```

### `git mate finish [<branch> | --all]`

You're done with a branch. Removes the worktree (if linked) or switches to the default branch (if in main worktree), then deletes the local branch ref.

With `--json`, it prints a single JSON document on stdout (`branch`, plus `worktree` and `path` if the
branch was checked out, `switchedTo` if the main worktree switched branches, `abortedOperation` if
`--force` aborted a rebase or the like, and `mainWorktree`).

Without `--force`, `finish` refuses to delete a branch with unpushed commits, to remove a linked
worktree with uncommitted changes, to switch the main worktree when local changes are in the way, or
to touch a worktree while a rebase, merge or the like is in progress there. `--force` discards the
changes and aborts the operation first (a branch being rebased is finished as it was before the
rebase).

Commits that are on no remote don't count as unpushed if their changes are already in the remote's
default branch. So a branch whose pull request was squash- or rebase-merged can be finished without
`--force`, even after its remote branch was deleted. This goes by the last fetch; run `git mate sync`
first if the merge is newer.

`--all` cleans up everything at once: it finishes the branch of every linked worktree (removing
worktrees with a detached HEAD too) and switches the main worktree to the default branch, finishing
the branch it was on. Branches that aren't checked out anywhere are left alone, and so is the default
branch: if it is checked out in a linked worktree, only that worktree is removed. Each worktree goes
through the same checks as a single `finish`, and also isn't touched while its detached HEAD has
commits no branch, remote-tracking branch or tag contains (`--force` overrides all of these). Whatever fails a check is skipped and the rest is still finished. With
`--json`, `data` holds `finished` (one entry per worktree, shaped like a single `finish`, without
`branch` for a detached HEAD, and with `branchKept: true` for the default branch), `skipped` (`branch`, `worktree`, `path`, and the `code`, `message` and
`retryWith` a single `finish` would have failed with) and `mainWorktree`.

`--dry-run` runs the same checks and reports what would be finished (or, with `--all`, skipped)
without changing anything; `--json` output then carries `dryRun: true`.

If the worktree you are in was already removed (say, finished from another shell), `git mate finish`
recognizes the vanished directory, finishes whatever is left of its branch and takes you to the main
worktree (`alreadyFinished` is `true` in `--json` output when nothing was left). Other commands run
from a vanished worktree continue in the main worktree as well.

```bash
git mate finish                     # finish current branch/worktree
git mate finish feature/login       # finish a specific branch from anywhere
git mate finish --all               # finish every worktree, back to the default branch
git mate finish --all --dry-run     # see what that would finish and skip
```

### `git mate overview`

Shows every local branch: where it is checked out (main worktree, a linked worktree, or
nowhere), whether that worktree has uncommitted changes or an unfinished rebase or merge, and
how the branch compares to its upstream (up to date, ahead, behind, diverged, remote gone, or
no upstream). The branch you are on is marked with `●`.

It only reads local state and never fetches, so ahead/behind counts are as of the last fetch;
run `git mate sync` to refresh them.

With `--json`, it prints `branches` (`branch`, `current`, `default`, `worktree`, `path`,
`dirty`, `operation` when checked out, `resolution` (the status of a conflict resolution
waiting for review, see `git mate resolve`), and `upstream` with `name`, `state`, `ahead`,
`behind`, or `null` without an upstream) and `detached` (worktrees with a detached HEAD).

To run it as `git overview`, add a git alias:

```bash
git config --global alias.overview "mate overview"
```

### `git mate sync`

Fetches all remotes and prunes stale remote-tracking references, then:

- Fast-forwards every local branch whose upstream is still present, including the current one
- Resolves branches that diverged from their upstream: resets them if the remote was rewritten (force-pushed) and they have no local work, otherwise merges the upstream in when that is conflict-free (`--diverged=rebase` rebases local commits onto the upstream instead, also for branches that aren't checked out; `--diverged=skip` leaves them alone); branches with conflicts or uncommitted changes in the way are left untouched and listed under "Needs attention" — sync never leaves a half-done merge or rebase behind
- Leaves branches you rebased locally but haven't pushed yet alone, listing them as needing a force-push instead of merging the old commits back in
- Points out when the current branch is behind the branch it is based on (e.g. `main` moved on since you branched), suggesting `git mate update`; with `--json` this is `currentBranch.behindBase` (`base`, `count`, and `mergedParent` if the branch it was stacked on has been merged)
- Offers to delete local branches whose remote was deleted (if their working tree is clean; a branch with unpushed commits is only preselected for deletion when everything on it is already in the default branch): pick delete, keep or ask later per branch, with branches already merged into the default branch preselected for deletion and the rest for asking again next sync (`--apply-recommended` applies those preselections without asking; `--delete <branch>` and `--keep <branch>` decide for single branches without asking, leaving the others as they are unless combined with `--apply-recommended`)
- Offers the same for local branches without an upstream (never pushed, or pushed without `-u`): pick push (`git push -u`), delete, keep local or ask later per branch. Branches whose commits already landed in the default branch (e.g. squash-merged) are preselected for deletion, the rest for asking again; a branch whose worktree has uncommitted changes can't be deleted. `--push <branch>` pushes one without asking. Kept branches are marked with `branch.<name>.mateLocal` and not offered again (`git config --unset branch.<name>.mateLocal` undoes that). The default branch, and repositories without a remote, are left out

```bash
git mate sync                       # fetch + prune, then bring every branch up to date
git mate sync --diverged=rebase     # rebase diverged branches onto their upstream instead of merging
git mate sync --diverged=skip       # only fast-forward; leave diverged branches untouched
git mate sync --delete feature/a --keep feature/b  # decide for these branches without the chooser
git mate sync --push feature/c      # push a branch that has no upstream yet, and track it
git config mate.sync.diverged rebase  # make rebase the default
```

With `--json`, sync doesn't ask: branches whose remote was deleted are listed with
`action: "deletion-candidate"`, branches without upstream with `action: "no-upstream"`, each
with a `detail`, their `recommended` action and `choices`, until a flag decides for them
(`pushed`, `deleted`, `kept`). A branch kept local is listed as `no-upstream` with reason
`kept local` and no `choices`. Branches named by `--delete`/`--keep`/`--push` that weren't
up for a decision are listed in `ignoredDecisions`; naming a branch that doesn't exist fails
before anything is fetched.

Sync never merges the default branch into your branches; `mate.autoMerge` and the
`--merge`, `--no-merge`, `--rebase` and `--ff-only` flags were removed. The
`mate.divergedStrategy` setting was renamed to `mate.sync.diverged`; the old name is still
read, with a warning, for now.

### `git mate update [<branch>...]`

Brings branches up to date with the branch they are based on: rebases them onto it (the
default) or, with `--merge`, merges it in. Without arguments it updates the current
branch; `--all` updates every local branch except the default branch.

The base is read from the commit graph, so it works for any branch, however it was created:

- A branch that contains commits of another local branch which the default branch doesn't
  have is **stacked** on that branch. When both have moved on since, the branch's reflog
  ("Created from …") decides which one is the parent.
- Any other branch is based on the **default branch**.
- If the branch it is stacked on was merged into the default branch since (also squash- or
  rebase-merged), the branch is rebased onto the default branch and the parent's commits
  are dropped.
- If several branches could be the base, the branch is skipped; name it with `--onto`.

All bases are detected before anything changes and stacked branches are updated after
their parents, so a whole stack moves along in one run. A rebase or merge only goes
through if it is conflict-free; otherwise the branch is left as it was and listed under
"Needs attention". Uncommitted changes in a branch's worktree are stashed and reapplied.
Branches that aren't checked out are updated without touching any worktree (rebasing them
uses `git replay`, Git 2.44+).

**Stacks.** When a branch you name is stacked on branches of which one is behind its own
base (say `foo` on `bar`, and `main` moved on), `update` asks whether to update those
first. `--stack` does so without asking, `--no-stack` never does and reports the base as
behind (`parentBehind` in `--json`). Set `mate.update.stack` to `true` or `false` to decide
once for all runs.

**Pushing.** `--push` pushes each updated (or already up-to-date) branch afterwards. It pushes where `git push` would: to
`branch.<name>.pushRemote` or `remote.pushDefault` if set, else to the upstream (setting
`origin` as upstream when there is none yet). A branch that is already merged and whose
upstream was deleted is not pushed, so the remote branch isn't brought back
(`push: "skipped"`). A rebased
branch that was pushed before needs a force-push: `--push` (same as `--push=ask`) asks
first, `--push=ff` only reports it, `--push=force` just does it. Fast-forwards are pushed
without asking. A force-push uses `--force-with-lease` against
what the last fetch saw, so it fails rather than overwrite commits someone else pushed
meanwhile.

**Fetching first.** `update` first fetches the branches it updates and the ones they are
based on, and nothing else (`git mate sync` brings everything up to date). Then:

- A base that is behind its remote is fast-forwarded. If that isn't possible, say because
  uncommitted changes are in the way, the remote-tracking branch (`origin/main`) is used
  instead. A base that has diverged from its remote is used as it is, with a warning.
- A branch to update that is behind its own remote branch is fast-forwarded before it is
  updated. If its remote branch has commits it never had and it has commits of its own, it
  is skipped: pull them in first. Having rebased, amended or reset it yourself is fine.

`--no-fetch` works with what is there locally, e.g. offline; set `mate.update.fetch` to
`false` to make that the default, and pass `--fetch` to fetch anyway. `--dry-run` fetches
too, but moves no branch. (`--sync` and `mate.update.sync` were removed.)

**Resolving conflicts with a coding agent.** `--resolve` hands a branch whose rebase or
merge would conflict to a coding agent, set with `mate.llm.provider`: `claude` (Claude
Code), or `custom` with a command line in `mate.llm.command`. git-mate starts the rebase or
merge in a hidden worktree under `.git/mate/resolve/<branch>/worktree` and the agent
finishes it there. It may amend or add commits and run the project's checks, but it may
not push. Your branch and your worktrees are left alone: the result is a **pending
resolution**, which you review and then accept or reject with `git mate resolve`. On a
terminal, `update` shows each result right away and asks what to do with it. Until then,
`update` and `sync` skip the branch and the branches stacked on it, and `finish` refuses it.

With `--resolve=auto`, `update` accepts the result itself and goes on with the branches
stacked on it, unless something came up: a commit went missing that the base doesn't
already have, the agent failed or wrote no summary, or a branch, tag, the stash or a remote
branch moved while the agent ran. Then the result stays pending, as with `--resolve`. git
can't tell who moved a ref, so any branch activity during the run, yours included, keeps
it pending. `--dry-run` runs no agent.

`mate.llm.model` is passed on to the agent (`--model` for claude). A `custom` command runs
with `sh -c` in the hidden worktree. It gets the prompt on stdin and in `GIT_MATE_PROMPT`,
the model in `GIT_MATE_MODEL`, and the file to write its summary to in
`GIT_MATE_SUMMARY_FILE`.

```bash
git config mate.llm.provider claude    # the agent to use
git mate update --resolve              # resolve conflicts, for review
git mate update --all --resolve=auto   # accept them unless something came up
git config mate.update.resolve review  # always resolve conflicts, for review
```

With `--json`, it prints a single JSON document with one entry per branch: `branch`,
`action` (`rebased`, `merged`, `up-to-date`, `skipped`, `failed`, or with `--resolve`,
`resolved` and with `--dry-run`, `would-resolve`), `base`, `baseSource`
(`default`, `stacked`, `mergedParent` or `onto`), `mergedParent` (the merged parent whose
commits were dropped), `strategy`, `behind`, `stashKept` (`true` when uncommitted changes
could not be reapplied and were left in the stash), `parentBehind`, `reason` / `hint` when
skipped or failed, `fastForwarded` (how many commits it was fast-forwarded by to match its
own remote branch first), and with `--push`, `push` (`pushed`, `forced`, `up-to-date`,
`needs-force-push`, `declined`, `no-remote`, `skipped` or `failed`) and `pushReason`.
With `--resolve`, a branch the agent worked on also has `resolution`, the same object
`git mate resolve show --json` prints (without patches); it has `accepted: "auto"` when
`--resolve=auto` accepted it, and the branch's `action` is then `rebased` or `merged`.
Next to `branches`, `fetched` tells whether a remote was contacted, and `bases` lists the
bases that differed from their remote: `branch`, `upstream`, `commits` (how many it lacked),
`action` (`fast-forwarded`, `used-upstream` or `diverged`) and `reason`.

```bash
git mate update                     # rebase the current branch onto its base
git mate update --merge             # merge the base in instead (--strategy=merge)
git mate update feature/a feature/b # update these branches (parents first)
git mate update --all               # update every branch, whole stacks included
git mate update --onto main         # rebase onto main, whatever the detected base
git mate update --all --dry-run     # preview
git mate update --stack             # also update the branches it is stacked on
git mate update --push              # push afterwards, asking before a force-push
git mate update --push=ff           # push afterwards, but never force-push
git mate update --no-fetch          # don't fetch first
git config mate.update.strategy merge  # merge by default
git config mate.update.fetch false     # don't fetch first by default
```

### `git mate resolve`

Reviews the conflict resolutions that `git mate update --resolve` left pending.

| Command | Does |
|---|---|
| `git mate resolve` | Lists the resolutions; on a terminal, with exactly one pending, opens its review |
| `git mate resolve show [<branch>]` | Shows the commit table, what the agent said, and any warnings |
| `git mate resolve open [<branch>]` | Moves the shell into the hidden worktree, to look at the result or fix it |
| `git mate resolve accept [<branch>]` | Moves the branch to the result and removes the hidden worktree |
| `git mate resolve reject [<branch>]` | Removes the hidden worktree and leaves the branch as it was |

The review shows the commit table and what the agent said, then asks
`[a]ccept [d]iff [o]pen [l]ater [r]eject`. The commit table puts each commit of the result
next to the one it was made from:

- `clean`: what git makes of it on the new base
- `resolved`: it conflicted (the table lists the files that did)
- `modified`: it didn't conflict, but was changed anyway
- `added`: a new commit
- `dropped`: missing, and not in the base
- `upstream`: missing because the base already has it

`<branch>` defaults to the resolution whose hidden worktree you are in. For `show` and
`open`, it also defaults to the only resolution there is. To change the result before
accepting it, `open` it, edit, and commit (or amend). Whatever is in the hidden worktree
when you accept it is what lands. `accept` checks the result again first. It refuses with
`branch_moved` if the branch moved since the agent started, with `resolution_failed`
if the result is broken (e.g. the rebase is still in progress), and with
`operation_in_progress` while the branch is being rebased or merged in its own worktree.
It then updates the worktree the branch is checked out in, keeping its uncommitted changes.

A resolution is `running` while the agent works, `pending` when it can be accepted,
`failed` when it can't be accepted as it is, and `orphaned` when git-mate was interrupted
but the agent is still running (`reject` stops it).

With `--json`, the list prints `resolutions`. `show` prints one resolution:
- `branch`, `status`, `strategy`, `base`, `worktree`, `provider`
- `resolvedBy` (`agent`, or `git` when the rebase or merge went through without conflicts in the hidden worktree and no agent ran)
- `durationMs`, `oldTip`, `newTip`, `summary`
- `commits` (each with `original`, `rewritten`, `subject`, `status`, `files` and `patch`: for resolved and modified commits, the diff from what git makes of the original, conflict markers included, to the result)
- `warnings` and `failures` (each `code` and `message`). Warnings keep `--resolve=auto`
  from accepting: `dropped` (commits are missing and not in the base), `refs-changed`
  (refs moved while the agent ran), `agent-failed` (it exited non-zero or was killed),
  `no-summary`. Failures make it `failed`: `worktree-missing`, `operation-in-progress`,
  `uncommitted-changes` (in the hidden worktree), `base-missing` (the result doesn't
  contain the base), `branch-commits-missing` (a merge lost the branch's first-parent line)
- `refsChanged`

`accept` prints `branch`, `oldTip`, `newTip`, `stashKept`, and `skippedChildren` (the
stacked branches to update now). `reject` prints `branch` and `stoppedAgent` (`true` when
it stopped an orphaned agent). Both also print `cd` when run from inside the hidden
worktree, which they remove: where the shell went instead. `open` prints `cd`, the
hidden worktree's path.

```bash
git mate resolve                    # list, or review the only pending one
git mate resolve show feature/a     # look at it
git mate resolve open feature/a     # cd into the hidden worktree
git mate resolve accept feature/a   # take it
git mate update --all               # then update the branches stacked on it
```

## JSON output

With `--json`, every command except `init` and `skill` prints exactly one JSON document on stdout:

```json
{"ok": true, "command": "new", "schemaVersion": 1, "data": {...}}
{"ok": false, "command": "new", "schemaVersion": 1, "error": {"message": "...", "code": "..."}, "data": {...}}
```

On failure, `error.code` tells what went wrong, and `data` (when present) gives details:

| Code | Meaning | `data` |
|------|---------|--------|
| `uncommitted_changes` | Uncommitted changes are in the way | `path` (the worktree), `retryWith` (flags that resolve it, in place of `--take-changes`/`--start-fresh` if given; empty: commit or stash first) |
| `unpushed_commits` | `finish` would lose unpushed commits whose changes aren't in the remote's default branch | `branch` (`path` for a detached HEAD under `--all`), `retryWith` |
| `operation_in_progress` | `finish` won't touch a worktree with a rebase, merge or the like in progress | `path`, `operation`, `retryWith` |
| `branch_not_found` | The branch doesn't exist (`checkout` also looked on the remotes) | `branch` |
| `invalid_pull_request_url` | `checkout` was given a URL that is not a pull request URL | |
| `remote_not_found` | No remote points to the pull request's repository | `number`, `url` |
| `pull_request_not_found` | The pull request doesn't exist on the remote | `number`, `url`, `remote` |
| `pull_request_branch_not_found` | No branch on the remote is at the pull request's head: it was opened from a fork, or its branch was deleted | `number`, `url`, `remote` |
| `ambiguous_pull_request_branch` | Several branches on the remote are at the pull request's head | `number`, `url`, `remote`, `branches` |
| `branch_exists` | `new` was given a branch that already exists | `branch` |
| `invalid_branch_name` | Not a valid branch name | `branch` |
| `default_branch` | Not possible with the default branch (`finish` it, or put it in a linked worktree) | `branch` |
| `decision_required` | A setting (or flag) is `ask`, but there is nobody to ask (`--json`, or no terminal); nothing was changed | `setting`, `retryWith` (flags that decide); for `update`, `branches` (each `branch` with the `parentBehind` it is stacked on) or `needsForcePush` (branches that would need a force-push) when known |
| `finish_current_branch` | `checkout --finish` was asked to check out the branch it would finish | `branch` |
| `llm_not_configured` | `update --resolve` without `mate.llm.provider` | `setting`, `available` (supported agent CLIs found on `PATH`) |
| `resolution_pending` | `finish` won't delete a branch with a resolution that isn't accepted or rejected yet | `branch` |
| `no_pending_resolution` | `resolve` found no resolution (for the branch named) | `branch` when named |
| `branch_required` | `resolve` couldn't tell which resolution was meant: name the branch | `resolutions` |
| `branch_moved` | `resolve accept`: the branch moved since the agent started; nothing changed, unless `stashKept` is `true`: the branch's worktree's uncommitted changes are then left in the stash | `branch`, `expected`, `actual`, `stashKept` |
| `resolution_failed` | `resolve accept`: the result can't be accepted as it is | `branch`, `failures` |
| `resolution_running` | `resolve accept`, `reject`: the agent is still running (`status` `running`; `accept` also refuses an `orphaned` one, which `reject` stops) | `branch`, `status` |
| `worktree_missing` | `resolve open`: the hidden worktree is gone; reject the resolution | `branch` |
| `stash_reapply_failed` | `new` succeeded, but carried-over changes could not be reapplied; they are kept in the stash | the command's usual result |
| `unsupported` | `--json` isn't supported by this command | |
| `error` | Anything else | |

## Installation

```bash
cargo install git-mate
```

### Shell Integration

Optionally add this to your shell config for shell completion and automatic `cd` support.
The shell integration defines a `git()` wrapper function — enable it explicitly via git config:

```bash
# Choose one: 'true' (safe — skips if git is already a function) or 'force' (always define)
git config --global mate.shellIntegration true
```

Then source the init script in your shell config:

```bash
# ~/.zshrc  or  ~/.bashrc
eval "$(command git-mate init zsh)"   # zsh
eval "$(command git-mate init bash)"  # bash
```

### AI coding agents

git-mate ships instructions for AI coding agents: when to use which command, why to pass
`--json`, and that the automatic `cd` doesn't reach an agent's shell. `git mate skill`
prints them. To make them available to Claude Code as a skill:

```bash
git mate skill install            # for all your projects (~/.claude/skills/git-mate)
git mate skill install --project  # for this repository (.claude/skills/git-mate)
git mate skill install --dir <dir>  # into another skills directory
```

The installed skill only holds its description and loads the instructions from
`git mate skill` whenever it is used, so it stays current when you upgrade git-mate. It
pre-approves `git mate skill` via `allowed-tools`; if your settings disable shell
execution in skills (`disableSkillShellExecution`), the skill can't load.

### Worktree location

Worktrees are created under a root directory, organized by repository and branch names. Set the root path in the git configuration:

```bash
# Set global defaults
git config --global mate.worktreeRoot "~/worktrees"

# Override for a specific repo (run inside that repo)
git config mate.worktreeRoot "../worktrees"
```

### Configuration reference

| Key | Values | Effect |
|-----|--------|--------|
| `mate.worktreeRoot` | path | Root directory for linked worktrees |
| `mate.defaultBranchMode` | `main` / `linked` | Default target for `git mate new` and `git mate checkout` |
| `mate.new.from` | `default` / `current` / any ref | Starting point for `git mate new` when `--from` is omitted (default: `default`) |
| `mate.new.changes` | `auto` / `take` / `startFresh` / `ask` | What `git mate new` does with uncommitted changes when neither `--take-changes` nor `--start-fresh` is given (default: `auto`) |
| `mate.new.copyConfig` | boolean | Copy ignored local config files into the new branch's worktree (default: `true`) |
| `mate.new.fetch` | boolean | Fetch from `origin` before `git mate new` branches from a remote ref, tag or commit (default: `true`) |
| `mate.checkout.finish` | `true` / `false` / `ask` | Finish the previous branch after `git mate checkout`, as with `--finish` (default: `false`) |
| `mate.sync.diverged` | `merge` / `rebase` / `skip` | How `git mate sync` handles branches that diverged from their upstream when `--diverged` is omitted (default: `merge`) |
| `mate.update.strategy` | `rebase` / `merge` | How `git mate update` brings in the base when `--strategy` (or `--rebase` / `--merge`) is omitted (default: `rebase`) |
| `mate.update.stack` | `ask` / `true` / `false` | Whether `git mate update` also updates the branches a branch is stacked on when they are behind (default: `ask`) |
| `mate.update.push` | `false` / `ff` / `ask` / `force` | Whether and how `git mate update` pushes afterwards; `true` means `ask` (default: `false`) |
| `mate.update.fetch` | boolean | Fetch the branches to update and their bases before `git mate update` (default: `true`) |
| `mate.update.resolve` | `false` / `review` / `auto` | Whether `git mate update` has a coding agent resolve conflicts, and whether it accepts the result itself (default: `false`) |
| `mate.llm.provider` | `claude` / `custom` | The coding agent for `update --resolve` |
| `mate.llm.command` | command line | The agent's command for `mate.llm.provider = custom` |
| `mate.llm.model` | model name | Passed on to the agent (optional) |
| `mate.shellIntegration` | `false` / `true` / `force` | Control the `git()` shell wrapper (default: `false`) |

Wherever a setting takes `ask`, git-mate asks on the terminal when the question comes up. Without
a terminal to ask on (or with `--json`), it refuses before changing anything whenever the question
could come up, with `decision_required` (`uncommitted_changes` for `mate.new.changes`) and the
flags that decide in `retryWith`. For `mate.update.push`, that is when a branch would need a
force-push (predicted as `--dry-run` does). `--dry-run` never needs a decision.
