# `git mate update --resolve` — implementation plan

Status: agreed design, not implemented. Out of scope: `git mate new <issue-url>`.

This file is a working plan, not documentation: delete it in the last PR (5, `docs`),
once README, `--help` and `skill/SKILL.md` describe the feature.

## Summary

When `update` hits a conflict, `--resolve` hands it to a coding agent (claude, copilot,
opencode, or a custom command) running as a subprocess in a hidden worktree. git-mate starts
the rebase or merge there; the agent finishes it with full freedom (resolve, amend, add
commits, run the project's checks), except pushing. The result is saved as a **pending
resolution** that a human (or calling agent) reviews and accepts with `git mate resolve`.
`--resolve=auto` accepts on its own when no warnings came up.

## Decisions

- **Providers** are agent CLIs run as subprocesses. No HTTP, no API keys.
- **No push**: forbidden in the prompt and, where the provider allows it, by its tool
  restrictions. No git config tricks.
- **No verify command.** The agent runs the checks it knows (from AGENTS.md, CLAUDE.md, …)
  and reports them; the user can run their own in the hidden worktree before accepting.
- **Hidden worktree** under `.git/mate/resolve/<branch>/worktree`, detached HEAD. The user's
  worktree is never touched until accept.
- **Review is persisted state**, handled by a separate `git mate resolve` subcommand.
- **Agent summary** is free text written to a file, guided to be short and reviewer-focused.

## User-facing surface

### Settings and flags

| Setting | Values | Flag |
|---|---|---|
| `mate.llm.provider` | `claude`, `copilot`, `opencode`, `custom` | — |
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
`reject` cd the shell out of the hidden worktree (to the branch's worktree, else the main
worktree) when run from inside it.

## Flow

1. `update` runs as today. A branch whose rebase/merge is conflict-free lands as today.
2. On `Integration::Conflict` with resolve enabled (and not `--dry-run`):
   1. Create `.git/mate/resolve/<branch>/`, `git worktree add --detach worktree <old-tip>`,
      always copy ignored local config files (reuse `fs::copy_ignored_files`) from the
      branch's worktree, else the main worktree (as `checkout` does). No setting or flag:
      the worktree is throwaway and the agent needs `.env` etc. to run checks. The
      "copied N files" message is info-level or suppressed, not part of the update report.
   2. Start the operation there: `git rebase --onto <base-tip> <boundary>` or
      `git merge --no-edit <base>`. It stops at the conflict.
   3. Snapshot `git for-each-ref` (all refs except the worktree's own HEAD).
   4. Write `state.json` (status `running`).
   5. Run the agent with cwd = worktree, prompt from `llm/prompt.rs`.
   6. Run the checks (below), classify commits, write `state.json` (status `pending`
      or `failed`).
   7. `review`: with a terminal, show the review prompt; otherwise report pending.
      `auto`: accept if there are no warnings and no hard failures, else pending.
3. Branches stacked on a branch whose resolution is pending (or failed/rejected) are
   skipped: "waiting for review of <parent>".
4. A later `update` of a branch with a pending resolution skips it with
   `hint: git mate resolve show <branch>`. `finish` of such a branch refuses until
   it's accepted or rejected.
5. `--dry-run --resolve` reports `"action": "would-resolve"` for conflicting branches
   without running anything.

### Checks (deterministic)

Hard failures (cannot accept; worktree kept):
- a rebase/merge still in progress in the hidden worktree
- uncommitted changes in it
- base tip is not an ancestor of HEAD
- merge strategy: HEAD's first-parent chain doesn't contain the old tip

Warnings (shown; block `auto`, not manual accept):
- an original commit is missing from the result (`dropped`)
- refs outside the worktree changed during the run (catches an attempted push, a fetch,
  a branch moved) — list which
- the agent exited non-zero, or wrote no summary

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
- new commit without a match → `added`; original without a match → `dropped`

For merges: classify the merge commit with `git show --remerge-diff` semantics (same
merge-tree computation on its two parents), plus `added` for commits after it.

### Accept

1. Load state, re-run checks against the worktree's **current** HEAD (manual fixes allowed),
   reclassify.
2. If the branch is checked out somewhere: stash its uncommitted changes (reuse
   `worktree_changes`).
3. `update-ref refs/heads/<branch> <HEAD> <old-tip>` (reuse `refs::update_ref_from`);
   on CAS failure: `branch_moved`, nothing changed.
4. Reset the checked-out worktree to the new tip and reapply the stash (as the
   `replay` path does today, `merge::reset_hard_in`).
5. `git worktree remove --force`, delete the state dir, prune.
6. Report; name stacked children that were skipped (`hint: git mate update <children>`).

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
  "pid": 12345, "pidStartedAt": "…",
  "startedAt": "…", "durationMs": 134000, "agentExitCode": 0,
  "refsBefore": { "refs/heads/main": "…", "…": "…" }
}
```

Commit table and warnings are recomputed on `show`/`accept`, never stored, so manual
changes in the worktree are always reflected.

A `running` state whose git-mate process is gone (`pid` not alive, or alive with a
different start time, guarding against pid reuse) is read as `failed`. This covers Ctrl-C,
a crash or a closed terminal without any signal handling: git-mate has none today, and
Ctrl-C kills it together with the agent. The hidden worktree stays for inspection and
`resolve reject`.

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
`branch_moved`, `llm_not_configured`.

## Providers

`llm::Provider::agent(prompt, cwd) -> Result<AgentRun>` (exit code, duration, log path).
Prompt passed as an argument. Flags to confirm against each CLI's current docs in PR 1:

| Provider | Invocation (to verify) | Push restriction |
|---|---|---|
| claude | `claude -p <prompt> --allowedTools … --disallowedTools "Bash(git push:*)"` (+ `--model`) | deny rule |
| copilot | `copilot -p <prompt> --allow-all-tools --deny-tool "shell(git push)"` | deny rule |
| opencode | `opencode run <prompt>` (+ `--model`); permissions via its config | prompt only, unless a per-run permission option exists |
| custom | `sh -c "$mate.llm.command"`, prompt on stdin and in `GIT_MATE_PROMPT` | prompt only |

The agent gets `GIT_MATE_SUMMARY_FILE` in its environment as well as the path in the prompt.
stdin is closed for real providers so a CLI that wants to ask something fails fast.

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
src/resolution/state.rs   paths, state.json read/write, listing pending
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

1. **`feat(llm)`: provider layer.** `llm/` module, `mate.llm.*` config, provider
   invocations verified against current CLI docs, custom command. Unit tests for
   argument construction and config parsing. Not wired to any command yet (could be
   `refactor`/`chore` if no user-facing change; pick when merging).
2. **`feat(update)`: `--resolve` with pending state and `git mate resolve accept|reject`.**
   `resolution/{state,workspace,run,checks,accept}`, `update_resolve`, `--resolve`/
   `mate.update.resolve` (`review` only), stacked-children skipping, `update`/`finish`
   guards for pending branches, minimal `resolve` listing. Test harness: a fake agent
   script in `tests/common` used via `mate.llm.provider=custom`.
3. **`feat(resolve)`: review.** `classify`, `resolve show [--json]` with patches,
   `resolve open`, interactive review prompt in `update` and bare `resolve`.
4. **`feat(update)`: `--resolve=auto`.** Auto-accept on no warnings; stacks continue in
   the same run.
5. **`docs`:** README, `--help` long text for `update` and `resolve`, `skill/SKILL.md`
   (agents: prefer resolving conflicts yourself; how to review/accept a pending one). Delete
   this plan (`docs/design/update-resolve.md`).

## Tests (integration, JSON and repo state only)

The fake agent script, driven by env vars set per test, can: resolve by taking one side
and continuing; also amend/add a commit; `--skip` a commit (→ `dropped`); leave the rebase
in progress (→ hard failure); move another branch (→ refs warning); exit non-zero; skip
writing the summary.

Cases:
- conflict without `--resolve` behaves as today
- `--resolve` → `action: resolved`, `status: pending`, branch ref unchanged, worktree exists
- `resolve accept` moves the ref; checked-out worktree updated, its uncommitted changes kept
- `resolve accept` after the branch moved → `branch_moved`, nothing changed
- `resolve reject` → worktree and state gone, branch unchanged
- manual commit in the hidden worktree before accept is what lands
- each warning and hard failure is reported; hard failure refuses accept
- stacked child skipped while parent pending; `--resolve=auto` updates the whole stack
- `auto` with a warning stays pending
- merge strategy end to end
- branch not checked out anywhere end to end
- `--dry-run --resolve` runs no agent
- `update`/`finish` on a branch with a pending resolution
- `llm_not_configured`
- `running` state with a dead pid is reported as `failed` and can be rejected

## Decisions on former open points

- **Config copy:** always copy ignored config into the hidden worktree; no
  `mate.update.copyConfig` (see Flow 2.1).
- **Cold builds:** accepted for v1; the prompt tells the agent to run only the checks it
  needs. A reusable worktree is deferred until there are complaints (stale state, cleanup).
- **Timeout:** none in v1. An interrupted run is detected by a stale `running` state
  (see State). Catching SIGINT to wait for the agent and write `failed` (`ctrlc` or `libc`)
  may come later; it only covers Ctrl-C.
