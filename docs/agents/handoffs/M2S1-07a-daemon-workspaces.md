# M2S1-07a-daemon-workspaces · issue #9

2026-12-19. The entry point for the whole task: workspaces, worktrees, git operations and checks in the daemon. The three stages are merged on `agent/astra/M2S1-07a-daemon-workspaces` (`f336ab3c`). On top of it, not committed yet: the integration work described here, and the rework of stage B's first review, described in its handoff.

No contract, schema, dependency or other crate was changed.

## What each part does

| Part | Files in `crates/atrium-daemon/src/` | Details |
|---|---|---|
| A: the foundation. Workspaces and roots, discovery, config and trust, safety blocks, process records, recovery, `SubscribeWorkspaces` | `workspaces.rs`, `workspaces/`, `blocks.rs`, part of `hub.rs` | Here |
| B: worktrees, reads, commit, push, pull request, merge | `worktrees.rs`, `worktrees/`, `git_ops.rs`, `git_ops/` | [M2S1-07a-b.md](M2S1-07a-b.md) |
| C: checks, and sessions in a worktree | `checks.rs`, `checks/`, `sessions/place.rs`, part of `sessions.rs` | [M2S1-07a-c.md](M2S1-07a-c.md), written before the merge |

Reviews: `docs/agents/reviews/M2S1-07a-a-neon-r1.md` and `-r2.md` (stage A), `M2S1-07a-b-neon-r1.md` (stage B: changes requested, now reworked and not reviewed again). C has none yet.

## How to use the shared parts

**A command**
- Run it through `run_command(inner, |inner, until| …)`. It answers by `until` and keeps the work alive if the client leaves. Pass the same `until` to everything the command waits for, and call `available` before a late change.
- Edit: `inner.ws.edit_until(inner, until)`. The deadline and a stop end the wait.
- The disk: `disk(stop, until, work)`, off the runtime's threads. `work` only reads and owns no lock, permit or `Inner`, because it can outlive the wait. In stage B, `check_checkout(&ctx, …)` and `look(&ctx, …)` take both from the git context.
- Git: `git_read(inner)`, with `stop_token()` as the cancel and `op: None`.
- A command whose work goes on after its answer stores the first state, answers, and continues in a task of its own with `git_ops::track`.

**What must be stored whatever happens** (the end of an operation, a process row, recovery)
- Edit: `inner.ws.edit(inner)`. It has its own 8 s, and a stop doesn't end it.

**A git write**
- `RootWrite::acquire(inner, &root, tree, until)` first, then Edit. Use `guard.git()` for every git call, and keep the guard until the outcome is stored. `until` covers both waits, and a stop ends them.
- A pull request is no write: `git_op_read(inner, &op_id)`.

**Locks and posting**
- Order: at most one root lock, then Edit, then the hub for a moment. Never wait for a root, git, the disk or a recorder while holding Edit, and never `await` while holding the hub.
- Store first, then post (`store_then_post`, or `edit.post` after the write).
- `ArchiveThread` changes a worktree's threads without Edit. So clone a worktree's summary under the same hub lock that posts it, after the store write.
- Use `inner.ws.store` for workspace records. The M1 test wrapper of `Store` doesn't have them.

**Processes**
- `Recorder::new(inner, None)` for checks and terminals. `intent` before the spawn, then `confirm`. Then `clear` if the cleanup was verified, else `unverified`.
- What may start: while Running everything, while Draining what the daemon waits for, while Stopping only the cleanup of a write that holds its root. After `stop_all` nothing.

**Config**
- `config::current(inner, &ws, &root, until)`, called without Edit. It returns Edit and the bytes it read, with their trust decided under that Edit.

**Start order:** processes, operations, runs, worktrees, lock files, logs, discovery, then checks may run.

## How the daemon stops

Sessions, workspaces and terminals are told at the same time, so the whole stop takes as long as the slowest one.

1. As soon as the phase is Stopping (`request_stop` calls `workspaces::stop_now`), the stop token ends every wait, disk look and short read of a command. The answer is `Busy` "Daemon stopping". Every operation is cancelled at the same moment, because closing the connections can take 2 s more.
2. Each operation cleans up and stores its outcome. Checks are interrupted.
3. When all have ended, or the time is over, `cleanup_token()` is cancelled. It ends the daemon's own overdue cleanups. Use it for whatever has to run after a cancel.
4. `closed` is set last, under Edit (waiting at most 1 s for it). No process starts after it.

| Limit | Value |
|---|---|
| `workspaces::stop_all` | 60 s: the write ends (7), `atrium-git` cleans up (8 + 7), the daemon cleans up or looks again (8 + 7), `atrium-git` checks a branch it deleted (8 + 7), storing (8). It was 8 s, which cut off a slow `merge --abort`. |
| `sessions::stop_all` | 17 s, as before |
| `Daemon::stopped`, for the last holder of the state | 2 s |
| `run_to_end`, for the runtime | 2 s |

`atrium-git` makes the context of its own cleanups, so the daemon can't cancel those. Each ends by itself within 8 + 7 s.

The limit is only used up by git that ignores its signals or by a disk that hangs. Past it, the stored intents are left to the next start.

- **The lock:** `stopped` lets go of it if everything ended in time. If an operation overran the 60 s, it still holds the state, and the lock goes when the process ends 2 to 4 s later.
- **A hanging disk look** doesn't keep the process: `main` now ends through `atrium_daemon::run_to_end`. Dropping the runtime would have waited for it without a limit.
- **Who waits for the daemon:** the app answers after 45 s (`REPLACE_LIMIT`) and goes on waiting. The systemd and launchd files set no stop timeout, so the system's own applies. I know them as 90 s for systemd and 20 s for launchd, and checked neither here. A launchd stop could then kill the daemon during a very slow cleanup. The next start handles that like a crash.

## Integration work: findings of stage A's second review

| Finding | Judgement | Change |
|---|---|---|
| 1. `RootWrite::acquire` waited a fresh 8 s for Edit, and the others had no Edit wait with a deadline | Valid | `edit_until`, used by `acquire`, `dispatch`, `config::current`, `registration::add` and all of stage B's commands. `PreparePush` and `PrepareMerge` didn't pass their deadline on at all. |
| 2. The waits ignored a stop | Valid | `before` and `disk` take the stop token, and so do the waits for the registration, the root and Edit. An operation that waited for its root is `Interrupted{cleaned: true}`, whichever of its two cancels comes first. |
| 2, in stage B | Valid, and worse than described | Stage B looked at the disk on the runtime's threads, and for lock files under Edit, once even under the hub's lock. One disk that hangs could have stopped the whole daemon. These looks now go through `disk`, outside Edit. |
| 3. Stored worktrees were counted as omitted | Valid | A stored worktree is never counted, also when its update wasn't stored. |

Also done:
- `stop_all`'s limit (above), and `run_to_end`.
- `discovery::git_error` gives `Busy` "Daemon stopping" for a process refused or cancelled by a stop, before it looks at the blocks.

**Left as it is:** `create_leaf` and `remove_empty_leaf` of `atrium-git` are synchronous and change the disk, so they still run on a runtime thread, while the root's lock is held. So do the looks of the recovery, when nothing else runs yet.

## Shared changes of the integration work

`main.rs` (one line) and `lib.rs` (`run_to_end`). From the rework of stage B: `lib.rs`, where `request_stop` calls `workspaces::stop_now`. Nothing in `checks*`, `sessions*`, `commands.rs` or `hub.rs`.

For the worker on those files: these still wait for Edit with `edit`, so a stop doesn't end them, and they wait up to 8 s more. Each should use `edit_until` if it is a command's wait:
- `commands.rs`, `create_rule`
- `sessions.rs`, the launch, when it has an `until`
- `checks/sink.rs`, `may_start`: a stop could end it too

`checks.rs`, where the state of a run is stored, is right with `edit`.

## Tests

See "Verification" for what was run.

| Test | Promise |
|---|---|
| `an_expired_command_waits_for_nothing`, `an_expired_command_doesnt_wait_for_edit` | One deadline for all waits of a command |
| `a_root_is_let_go_at_the_deadline_while_edit_is_held` | `RootWrite::acquire` |
| `a_stop_ends_every_wait_of_a_command` | Edit, registration, root, disk. `edit` goes on waiting. |
| `a_stop_leaves_a_look_at_the_disk_that_hangs` | Command, daemon and runtime end while the look still hangs |
| `a_stop_interrupts_an_operation_that_waits_for_its_root` | Its outcome |
| `a_stop_is_bounded_and_closes_at_its_end`, `a_stop_waits_for_a_slow_cleanup` | `stop_all` |
| `a_probe_that_a_stop_refused_says_so` | `git_error` |
| `a_stored_tree_whose_update_found_the_disk_full_isnt_omitted` | Finding 3 |
| `a_refresh_doesnt_undo_a_commit_that_ended_meanwhile`, `a_stop_cancels_a_short_read` | The two gaps that stage B's handoff named |

Without a test: that a look at the disk is off the runtime and outside Edit in each of stage B's places. No test can make a local disk hang there. `SetWorktreeBase`, `CreateWorktree`, `RemoveWorktree` and `RefreshWorktree` wait for Edit with `edit_until` after their reads, which was checked by reading.

## Verification

On the final code, with the integration work and the rework of stage B (Linux, Rust 1.99.1):
- `cargo fmt --all -- --check`, `git diff --check` and clippy `--all-targets -- -D warnings`: clean.
- All `atrium-daemon` tests: 319 passed, 0 failed, 38 ignored (34 belong to other tasks, the other 4 are under "Still to run").
- The unit tests, `m2s1_git`, `m2s1_worktrees`, `m2s1_recovery` and `m2s1_workspaces` 12 more times, 4 copies at once: no failure.

Defects put back one at a time in a copy, each making its test fail: 21 for the integration work, 29 for the rework. Stage B's handoff lists its own.

## Decisions of stage A

- A root must be spelled canonically. Refused: a symlink to a checkout, a folder inside a root, duplicate paths or common directories, home, `/`, and Atrium's data, runtime and slots folders.
- A workspace needs at least one root when it is created. Removing the last one leaves it empty. Without a name it gets that of its first root's folder.
- Registration is final once it is stored. If storing what was discovered then fails, the daemon posts what was stored, counts the rest as omitted and stops.
- With a full disk the daemon starts and shows what is stored.
- Trust belongs to the bytes that were read. A failed read never gives trust.
- Discovery never runs `status`, filters or hooks.
- A slot block also protects its workspace and the removal of each of its roots.

## Known limits

- **A folder that was deleted and made again** is now known by when it was born, and Atrium leaves it alone. Not seen: one made again within about 5 minutes of the creation, with the same inode. Closing that needs a birth time in `LeafId` (a CR, in `atrium-core`). On a file system without birth times Atrium removes no worktree. Stage B's handoff has the details. `sessions/place.rs` compares only the `LeafId`.
- The subscription never merges updates (`Keep`). A queue above 8 MiB closes the connection until M2S1-07b's work on `conn.rs`.
- Stage C's known limits are in its handoff.

## Still to run

| What | Where |
|---|---|
| The daemon's tests and clippy | macOS |
| `m2s1_git`, `m2s1_worktrees`, `m2s1_recovery`, `m2s1_workspaces` | git 2.39. The tests here only fake the version check. |
| `start_thread_in_new_worktree`, `draining_lets_a_run_start_its_next_check`, `req6_recovery_order` | Here. They waited for stage B, which is merged now, and are still ignored. They are stage C's. |
| `s13_killed_during_check_commit_and_terminal` | After M2S1-07b (its terminal part) |

## For M2S1-07b

- `terminals::recover` runs after `workspaces::recover` and posts the state that it stored. Process rows of terminals are already handled by `blocks::recover`.
- `terminals::stop_all` runs at the same time as the other two.
- `checks::logs::output` is what `OpenCheckOutput` needs. See stage C's handoff.
