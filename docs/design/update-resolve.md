# `git mate update --resolve` — implementation plan

Status: agreed design, not implemented. Out of scope: `git mate new <issue-url>`.

This file is a working plan, not documentation: delete it in the last PR (5, `docs`),
once README, `--help` and `skill/SKILL.md` describe the feature.

## Summary

When `update` hits a conflict, `--resolve` hands it to a coding agent (claude, or a
custom command) running as a subprocess in a hidden worktree. git-mate starts
the rebase or merge there; the agent finishes it with full freedom (resolve, amend, add
commits, run the project's checks), except pushing. The result is saved as a **pending
resolution** that a human (or calling agent) reviews and accepts with `git mate resolve`.
`--resolve=auto` accepts on its own when no warnings came up.

## Decisions

- **Providers** are agent CLIs run as subprocesses. No HTTP, no API keys. Only claude for
  now (plus `custom`); the `Provider` enum stays so other CLIs (copilot, opencode) can be
  added later.
- **No push**: forbidden in the prompt and, where the provider allows it, by its tool
  restrictions. No git config tricks.
- **No verify command.** The agent runs the checks it knows (from AGENTS.md, CLAUDE.md, …)
  and reports them; the user can run their own in the hidden worktree before accepting.
- **Hidden worktree** under `.git/mate/resolve/<branch>/worktree`, detached HEAD, created
  with `git worktree add --lock` so plain `git worktree prune`/`remove` leave it alone. The
  user's worktree is never touched until accept.
- **Hidden from other commands**: `git::list_worktrees()` drops entries under
  `<git-common-dir>/mate/resolve/`, so `finish --all`, `overview`, `checkout`, `sync` and
  shell completion never see (or remove) it. Only `resolution/` lists them, through its own
  function.
- **Pending branches are frozen**: every command that rewrites, resets or deletes a branch
  (`update`, `sync`, `finish`, `finish --all`) skips or refuses a branch with a resolution
  in `running`, `pending`, `failed` or `orphaned` state, and skips branches stacked on it.
  One helper, `resolution::state::blocking(branch)`, used by all of them.
- **Review is persisted state**, handled by a separate `git mate resolve` subcommand.
- **Agent summary** is free text written to a file, guided to be short and reviewer-focused.

## User-facing surface

### Settings and flags

| Setting | Values | Flag |
|---|---|---|
| `mate.llm.provider` | `claude`, `custom` | — |
| `mate.llm.command` | command line, for `custom` | — |
| `mate.llm.model` | optional, passed through | — |
| `mate.update.resolve` | `false` (default), `review`, `auto` | `--resolve[=review\|auto]`, `--no-resolve` |

`--resolve` without a value means `review`. Without `mate.llm.provider`, `--resolve` fails
before doing anything (`llm_not_configured`; the hint names the supported CLIs found on
`PATH`).

### `git mate resolve`

| Command | Does |
|---|---|
| `resolve` | Lists pending resolutions; with a terminal and exactly one pending, opens its review |
| `resolve show [<branch>] [--json]` | Commit table, agent summary, warnings; `--json` adds per-commit patches |
| `resolve open [<branch>]` | cd into the hidden worktree (shell protocol) |
| `resolve accept [<branch>]` | Re-check, move the ref (CAS), update the checked-out worktree, clean up |
| `resolve reject [<branch>]` | Remove the hidden worktree; branch unchanged |

`<branch>` defaults to the pending resolution whose worktree contains the cwd. `accept` and
`reject` run from inside the hidden worktree first `set_current_dir` to the branch's
worktree, else the main worktree (as `finish_all.rs` does), **before** removing anything,
so the later `git worktree prune` and reporting don't run in a deleted directory; then they
emit the shell cd to the same place.

## Flow

1. `update` runs as today. A branch whose rebase/merge is conflict-free lands as today.
2. On `Integration::Conflict` with resolve enabled (and not `--dry-run`):
   1. Create `.git/mate/resolve/<branch>/`,
      `git worktree add --lock --reason "git-mate resolve" --detach worktree <old-tip>`,
      always copy ignored local config files (reuse `fs::copy_ignored_files`) from the
      branch's worktree, else the main worktree (as `checkout` does). No setting or flag:
      the worktree is throwaway and the agent needs `.env` etc. to run checks. The
      "copied N files" message is info-level or suppressed, not part of the update report.
   2. Start the operation there, always on the SHAs recorded in step 1's snapshot (the
      same `base-tip` that `integrate.rs` found conflicting, whether `base_ref` is a local
      or a remote ref), never on a ref name that may have moved:
      `git rebase --onto <base-tip> <boundary>`, or
      `git merge --no-edit -m "<msg>" <base-tip>` with `<msg>` the message today's merge
      path produces for `base_ref` (`Merge branch 'main' into feature-x`, or the
      remote-tracking wording), so the result matches a conflict-free update.
   3. Check how it ended, and launch the agent only in the first case:
      - **stopped at a conflict** (operation in progress and `git ls-files -u` not empty):
        continue with step 4.
      - **finished without stopping** (e.g. rerere replayed a recorded resolution, or the
        rebase machinery succeeds where `git replay` gave up): no agent. Run the checks and
        classification and save a resolution with `"resolvedBy": "git"` and the note
        `completed without conflicts`; `review` keeps it pending, `auto` accepts it.
      - **failed to start or stopped for another reason** (error, no unmerged paths): abort
        any operation, remove the hidden worktree and state dir, and report the branch as
        today's `needs_attention` conflict with the git error in the hint.
   4. Snapshot the watched refs (see Checks) and write `state.json` (status `running`).
   5. Run the agent with cwd = worktree, prompt from `llm/prompt.rs`; record its pid and
      start time in `state.json`. It stays in git-mate's process group, so Ctrl-C reaches
      both. A drop guard on the `Child` kills it if git-mate returns early or unwinds from
      a panic (the default `panic = "unwind"`; don't switch to `abort`).
   6. On agent exit, compare the watched refs once and **store** the result as
      `refsChanged` in `state.json`. Then run the remaining checks, classify commits,
      write `state.json` (status `pending` or `failed`).
   7. `review`: with a terminal, show the review prompt; otherwise report pending.
      `auto`: accept if there are no warnings and no hard failures, else pending.
3. Branches stacked on a branch whose resolution is running, pending, failed or orphaned
   are skipped: "waiting for review of <parent>".
4. Pending branches are frozen (see Decisions): a later `update` or `sync` skips the
   branch with `hint: git mate resolve show <branch>` (no rebase, no merge, no deletion as
   merged), and skips its stacked children; `finish <branch>` refuses; `finish --all`
   skips it and names it in the report. `overview` marks it `resolution pending`.
5. `--dry-run --resolve` reports `"action": "would-resolve"` for conflicting branches
   without running anything.

### Checks (deterministic)

Hard failures (cannot accept; worktree kept):
- a rebase/merge still in progress in the hidden worktree
- uncommitted changes in it
- base tip is not an ancestor of HEAD
- merge strategy: HEAD's first-parent chain doesn't contain the old tip

Warnings (shown; block `auto`, not manual accept):
- an original commit is missing from the result and its patch is not already in the base
  (`dropped`). Missing commits whose patch-id is in `boundary..base-tip` (as
  `git cherry` reports them) are classified `upstream`, with no warning: rebase drops
  those on its own, and the prompt allows `--skip` for them.
- `refsChanged` is not empty — list which. Computed **once, when the agent exits**, and
  stored; never recomputed later, so a fetch or commit the user makes after the run never
  shows up. The watched set is what the agent could plausibly touch and is told not to:
  - `refs/heads/*` and `refs/tags/*`: any change during the run
  - `refs/stash`: any change
  - `refs/remotes/*`: only entries whose reflog message is `update by push` and whose
    timestamp falls inside the run window. A fetch (IDE auto-fetch etc.) is ignored.

  Changes the user makes in their own worktrees during the run (a commit on another
  branch) are still reported: git can't tell who moved a head. The warning names the refs
  so it's easy to dismiss with a manual accept; `--help` for `--resolve=auto` says that
  other branch activity during the run keeps the result pending.
- the agent exited non-zero, or wrote no summary

Only the worktree-derived checks (hard failures, classification, `dropped`) are recomputed
on `show`/`accept`.

### Commit classification

Pair original commits (`boundary..old-tip`) with new ones (`base-tip..HEAD`) by patch-id,
then subject, then `git range-diff` pairing. For each pair, compute the **resolution diff**:

```
auto = git merge-tree --write-tree --merge-base=<C^> <C'^> <C>   # may contain markers
git diff <auto> <C'>
```

- empty diff and merge-tree reported no conflicts → `clean`
- merge-tree reported conflicts → `resolved` (+ files)
- non-empty diff without conflicts → `modified` (+ files)
- new commit without a match → `added`; original without a match → `upstream` if its
  patch is in `boundary..base-tip`, else `dropped`

For merges: classify the merge commit with `git show --remerge-diff` semantics (same
merge-tree computation on its two parents), plus `added` for commits after it.

### Accept

1. Load state; refuse while the status is `running` or `orphaned` (agent still alive).
   Re-run the worktree checks against its **current** HEAD (manual fixes allowed),
   reclassify.
2. Pre-check: `refs/heads/<branch>` must still be `oldTip`, else `branch_moved` with
   nothing changed. This runs before anything is stashed.
3. If cwd is inside the hidden worktree, `set_current_dir` out of it (see
   `git mate resolve`).
4. If the branch is checked out somewhere: stash its uncommitted changes (reuse
   `worktree_changes`).
5. `update-ref refs/heads/<branch> <HEAD> <old-tip>` (reuse `refs::update_ref_from`).
   If the CAS still fails (the branch moved between steps 2 and 5), pop the stash back
   into the worktree, then `branch_moved`; if the pop conflicts, keep the stash and
   report it (`stashKept`) instead of claiming nothing changed.
6. Reset the checked-out worktree to the new tip and reapply the stash (as the
   `replay` path does today, `merge::reset_hard_in`).
7. `git worktree unlock`, `git worktree remove --force`, delete the state dir, prune.
8. Report; name stacked children that were skipped (`hint: git mate update <children>`).

Reject: refuse while `running`; for `orphaned`, first terminate the agent (`agentPid`,
after re-checking its start time: SIGTERM, wait, then SIGKILL) and re-check it's gone. Then step 3, unlock, remove the
worktree and state dir, prune.

## State

`.git/mate/resolve/<branch>/` (branch name path-encoded for slashes):

```
state.json     # see below
summary.txt    # written by the agent
agent.log      # agent stdout/stderr, for debugging
worktree/      # the hidden worktree
```

```json
{
  "version": 1,
  "branch": "feature-x",
  "strategy": "rebase",
  "base": { "branch": "main", "tip": "…", "boundary": "…" },
  "oldTip": "…",
  "provider": "claude",
  "status": "running | pending | failed",
  "resolvedBy": "agent | git",
  "pid": 12345, "pidStartedAt": "…",
  "agentPid": 12346, "agentStartedAt": "…",
  "startedAt": "…", "durationMs": 134000, "agentExitCode": 0,
  "refsBefore": { "refs/heads/main": "…", "…": "…" },
  "refsChanged": [ { "ref": "refs/heads/other", "before": "…", "after": "…" } ]
}
```

The commit table, hard failures and `dropped` are recomputed on `show`/`accept`, never
stored, so manual changes in the worktree are always reflected. `refsChanged` is stored
once at agent exit (see Checks); `refsBefore` is kept only for debugging.

A `running` state is read from both processes (each checked by pid **and** start time,
guarding against pid reuse):
- git-mate alive → `running`
- git-mate gone, agent alive → `orphaned` (a crash or abort that skipped the guard, or a
  closed terminal whose hangup didn't reach the agent): accept refuses, reject
  kills the agent first, `show` says so.
- both gone → `failed`. This covers Ctrl-C (it reaches the whole foreground process group,
  agent included, and the guard covers the rest) and crashes without any signal handling; git-mate has none today.

The hidden worktree stays for inspection and `resolve reject`.

## JSON shapes

`update` outcome for a resolved branch (review mode):

```json
{
  "branch": "feature-x",
  "action": "resolved",
  "resolution": {
    "status": "pending",
    "worktree": "/repo/.git/mate/resolve/feature-x/worktree",
    "provider": "claude",
    "durationMs": 134000,
    "oldTip": "…", "newTip": "…",
    "summary": "…",
    "commits": [
      { "original": "a1b2c3d", "rewritten": "…", "subject": "…", "status": "clean" },
      { "original": "d4e5f6a", "rewritten": "…", "subject": "…", "status": "resolved", "files": ["src/config.rs"] }
    ],
    "warnings": [],
    "failures": []
  },
  "hint": "git mate resolve accept feature-x"
}
```

With `auto` and no warnings: `"action": "rebased"|"merged"`, same `resolution` block with
`"status": "accepted", "accepted": "auto"`. `resolve show --json` returns the `resolution`
block with a `patch` per non-clean commit. `resolve accept --json` returns
`{ branch, oldTip, newTip, stashKept, skippedChildren }`; errors use codes
`no_pending_resolution`, `resolution_failed` (hard failures, with `failures`),
`branch_moved`, `llm_not_configured`, `resolution_running` (accept/reject while the agent
is alive). Commit `status` is one of `clean`, `resolved`, `modified`, `added`, `dropped`,
`upstream`; `resolution` also carries `resolvedBy` and, when non-empty, `refsChanged`.

## Providers

`llm::Config::read()` reads `mate.llm.*`; `Config::invocation(prompt, summary_file)` builds
the command line, `Invocation::spawn(cwd, log_path)` starts it and returns a
`RunningAgent` (pid; kills the agent on drop), `RunningAgent::wait()` gives an `AgentRun`
(exit code, duration, log path). Done in PR 1:

| Provider | Invocation | Push restriction |
|---|---|---|
| claude | `claude -p <prompt> [--model m] --allowedTools Bash,Read,Edit,Write,Glob,Grep --disallowedTools "Bash(git push:*)"` (tool lists last: they are variadic) | deny rule |
| custom | `sh -c "$mate.llm.command"`, prompt on stdin and in `GIT_MATE_PROMPT`, model in `GIT_MATE_MODEL` | prompt only |

The agent gets `GIT_MATE_SUMMARY_FILE` in its environment as well as the path in the prompt.
stdin is empty for real providers so a CLI that wants to ask something fails fast.

Deferred: copilot (`copilot -p <prompt> --allow-all-tools --deny-tool=shell(git push)`,
deny wins over allow) and opencode (`opencode run [--model provider/model] <prompt>`; no
documented per-run permission option, so prompt only). Both checked against their docs in
Dec 2026; adding one is a `Provider` variant, its invocation and an entry in `KNOWN_CLIS`.

### Prompt (outline, `llm/prompt.rs`)

- Context: repo, branch, base, strategy, that a `<rebase|merge>` is stopped at a conflict
  in this worktree, the original commit list.
- Task: finish it. Resolve every conflict preserving the intent of both sides; you may amend
  commits, add commits and fix code that breaks without a textual conflict; follow the
  project's conventions (AGENTS.md etc.); run the checks the project uses if practical.
  This worktree starts with no build output, so a build may be slow: run the checks you
  need, not every one.
- Rules: never push; don't touch other branches, tags or the stash; don't abort; don't
  `--skip` a commit unless its changes are already in the base (say so in the summary).
- Summary: write to `<file>`, plain text, ≤ ~6 short lines, for a reviewer who sees the
  commit list and can open the diffs: per real conflict which intent was kept and how;
  changes outside conflicts and why; commits added/dropped/squashed and why; checks run
  and results (or none); anything uncertain. Omit what went as expected.

## Interactive review

```
feature-x: rebased onto main, conflicts resolved by claude (2m 14s)

    =  a1b2c3d  Add parser skeleton
    ✎  d4e5f6a  Use new config API        resolved  src/config.rs, src/main.rs
    ±  9f8e7d6  Wire parser into CLI      modified  src/cli.rs
    +  1234abc  Fix call to renamed fn    added

  Agent says:
    …(summary, cut at ~8 lines with a pointer to `git mate resolve show`)

  [a]ccept  [d]iff  [o]pen  [l]ater  [r]eject
```

`d` pages the resolution diffs of non-clean commits and returns; `o` leaves it pending and
cds into the worktree; `l`, Ctrl-C and EOF leave it pending; no default on Enter. Reuse the
shortcut-letter handling from `sync_chooser`.

## Code layout

```
src/llm/mod.rs            declarations only
src/llm/provider.rs       Provider enum, config reading, invocation per CLI
src/llm/prompt.rs         resolve prompt
src/resolution/mod.rs     declarations only
src/resolution/state.rs   paths, state.json read/write, listing pending, `blocking(branch)`,
                          process liveness (running/orphaned/failed)
src/resolution/workspace.rs  hidden worktree create/remove, start operation
src/resolution/run.rs     snapshot refs, call agent, finish → pending/accepted
src/resolution/checks.rs  hard failures and warnings
src/resolution/classify.rs   commit pairing and resolution diffs
src/resolution/accept.rs  accept/reject
src/cmd/update_resolve.rs glue from update's Conflict branch
src/cmd/resolve.rs        `git mate resolve` args and dispatch
src/cmd/resolve_report.rs human output and interactive review
```

## Pull requests

1. **`feat(llm)`: provider layer.** `llm/` module, `mate.llm.*` config, claude and
   custom invocations, prompt. Unit tests for argument construction, config parsing and
   running a custom agent. Not wired to any command yet. *Done on `feat/llm-provider`.*
2. **`feat(update)`: `--resolve` with pending state and `git mate resolve accept|reject`.**
   `resolution/{state,workspace,run,checks,accept}`, `update_resolve`, `--resolve`/
   `mate.update.resolve` (`review` only), stacked-children skipping, hidden worktrees
   filtered from `list_worktrees()`, `update`/`sync`/`finish`/`finish --all` guards for
   pending branches, `overview` marker, minimal `resolve` listing. Test harness: a fake
   agent script in `tests/common` used via `mate.llm.provider=custom`.
   *Done on `feat/update-resolve`*, with these differences from the plan above:
   - The agent runs whenever the operation stopped in progress, also with no unmerged
     paths (rerere with `autoUpdate` stops a rebase that way); only a failure to start
     at all gives the plain conflict outcome, with the error in `reason`.
   - `dropped`: an original commit with neither its patch-id nor its subject in
     `base-tip..HEAD`; PR 3's classification replaces this.
   - Until `resolve show` exists, hints name `resolve accept` (pending) or
     `resolve reject` (failed, orphaned).
   - `finish` refuses with `resolution_pending`; `sync` also skips branches containing
     a resolution's `oldTip` (stacked children), except the default branch.
   - `startedAt` is unix seconds; process start times come from `ps -o stat=,lstart=`,
     and a zombie counts as gone.
   - The agent gets `GIT_EDITOR=true`, so `rebase --continue` never waits for an editor.
3. **`feat(resolve)`: review.** `classify`, `resolve show [--json]` with patches,
   `resolve open`, interactive review prompt in `update` and bare `resolve`.
   *Done on `feat/resolve-review`*, with these differences from the plan above:
   - A failed resolution is hinted to `resolve show` too, and its prompt leaves out
     accept; only an orphaned one is hinted to `resolve reject`.
   - `show` and `open` fall back to the only resolution outside a hidden worktree;
     `accept` and `reject` still need the branch named.
   - `open` fails with a new error code, `worktree_missing`, when the hidden worktree
     is gone.
   - `update` does not repeat the agent's summary in its prompt, since its report has
     just printed it.
   - `range-diff` keeps git's default matching threshold, so a small commit the agent
     both rewords and changes a lot shows as added plus dropped, with a warning, rather
     than risk matching unrelated commits and hiding a dropped one.
4. **`feat(update)`: `--resolve=auto`.** Auto-accept on no warnings; stacks continue in
   the same run.
   *Done on `feat/resolve-auto`*, with these differences from the plan above:
   - `--dry-run --resolve=auto` can't know whether the result would be accepted, so it
     reports the branches stacked on a `would-resolve` branch as if it were (e.g.
     `rebased`), not as waiting for review.
   - If accepting fails (e.g. the branch moved during the run), the resolution stays
     pending, as with `review`, and the outcome's `reason` says
     `could not accept it on its own: …`. The human report doesn't show that reason.
5. **`docs`:** README, `--help` long text for `update` and `resolve`, `skill/SKILL.md`
   (agents: prefer resolving conflicts yourself; how to review/accept a pending one). Delete
   this plan (`docs/design/update-resolve.md`).

## Tests (integration, JSON and repo state only)

The fake agent script, driven by env vars set per test, can: resolve by taking one side
and continuing; also amend/add a commit; `--skip` a commit (→ `dropped`); leave the rebase
in progress (→ hard failure); move another branch (→ refs warning); push to a local bare
remote (→ refs warning via `update by push`); run `git fetch` (→ no warning); stay alive in
the background after git-mate exits (→ `orphaned`); exit non-zero; skip writing the
summary.

Cases:
- conflict without `--resolve` behaves as today
- `--resolve` → `action: resolved`, `status: pending`, branch ref unchanged, worktree exists
- `resolve accept` moves the ref; checked-out worktree updated, its uncommitted changes kept
- `resolve accept` after the branch moved → `branch_moved`, nothing changed, the
  checked-out worktree's uncommitted changes still in place (not stashed)
- `resolve reject` → worktree and state gone, branch unchanged
- `resolve accept` and `resolve reject` run with cwd inside the hidden worktree succeed
- refs moved after the run (commit on main, fetch) don't appear in `resolve show --json`
- a commit cherry-picked to the base is `upstream`, not `dropped`, and `auto` accepts
- operation that completes without conflicts in the hidden worktree (rerere) → no agent
  run, `resolvedBy: git`; one that fails to start → plain conflict outcome, no state left
- merge strategy with a remote base (`origin/main`): the merge commit's second parent is
  `state.base.tip`
- hidden worktree absent from `overview --json` and untouched by `finish --all`
- `sync` neither rebases nor deletes a pending branch, and skips its stacked children
- manual commit in the hidden worktree before accept is what lands
- each warning and hard failure is reported; hard failure refuses accept
- stacked child skipped while parent pending; `--resolve=auto` updates the whole stack
- `auto` with a warning stays pending
- merge strategy end to end
- branch not checked out anywhere end to end
- `--dry-run --resolve` runs no agent
- `update`/`finish`/`finish --all` on a branch with a pending resolution
- `llm_not_configured`
- `running` state with both pids dead is reported as `failed` and can be rejected;
  with the agent alive it's `orphaned`, accept refuses, reject kills the agent then removes

## Decisions on former open points

- **Config copy:** always copy ignored config into the hidden worktree; no
  `mate.update.copyConfig` (see Flow 2.1).
- **Cold builds:** accepted for v1; the prompt tells the agent to run only the checks it
  needs. A reusable worktree is deferred until there are complaints (stale state, cleanup).
- **Timeout:** none in v1. An interrupted run is detected by a stale `running` state
  (see State). Catching SIGINT to wait for the agent and write `failed` (`ctrlc` or `libc`)
  may come later; it only covers Ctrl-C.
