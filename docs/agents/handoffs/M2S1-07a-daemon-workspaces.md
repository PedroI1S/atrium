# M2S1-07a-daemon-workspaces · issue #9

2026-12-28. This handoff covers the three stages of issue #9. The last round is the rework of [stage C's third review](#third-review-of-stage-c). It starts at `283e2973`, where `dev` is merged at `bc0fc0c6`. [Stage B's handoff](M2S1-07a-b.md) explains the admission decision, the store limits, the tests and what needed work in `atrium-git` before merge.

No contract, schema, dependency or other crate was changed.

## What each part does

| Part | Files in `crates/atrium-daemon/src/` | Details |
|---|---|---|
| A: the foundation. Workspaces and roots, discovery, config and trust, safety blocks, process records, recovery, `SubscribeWorkspaces` | `workspaces.rs`, `workspaces/`, `blocks.rs`, part of `hub.rs` | Here |
| B: worktrees, reads, commit, push, pull request, merge | `worktrees.rs`, `worktrees/`, `git_ops.rs`, `git_ops/` | [M2S1-07a-b.md](M2S1-07a-b.md) |
| C: checks, and sessions in a worktree | `checks.rs`, `checks/`, `sessions/place.rs`, part of `sessions.rs` | [M2S1-07a-c.md](M2S1-07a-c.md) |

**Reviews**, all in `docs/agents/reviews/`:

| Review | Of | State |
|---|---|---|
| `M2S1-07a-a-neon-r1.md`, `-r2.md` | A | Reworked |
| `M2S1-07a-b-neon-r1.md` | B | Reworked |
| `M2S1-07a-c-astra-r1.md` | C | Reworked |
| `M2S1-07a-ab-astra-r3.md` | A and B, at `697f6b75` | **Changes requested.** Done: 4, 6, 8, 10, 11, 12, 14, 15, and of 7, 9 and 13 what is in the daemon. Open: 1, 2, 3, 5, 16, and the rest of those three. |
| `M2S1-07a-ab-astra-design.md` | The design for the two rounds after it | Its daemon part is followed, with the differences that stage B's handoff lists |
| `M2S1-07a-c-neon-r2.md` | C | Stage C reworked the session and check paths. Its handoff describes those changes. |
| `M2S1-07a-ab-neon-r4.md` | A and B | All nine findings addressed in this tree. The previously deferred findings remain open. |
| `M2S1-07a-c-opus-r3.md` | C | All six findings done, see the next section. |

## Third review of stage C

Each test below was seen to fail with its fix taken out, unless it says otherwise. They are in `sessions/tests.rs` and `checks/tests/starts.rs`.

| Finding | What holds now | Test |
|---|---|---|
| 1. A full disk kept the daemon from starting | If a full disk refuses to archive a failed start, the daemon starts. The thread stays hidden, in the hub too, and is archived when there is space. Any other store error still fails the start. | `a_restart_on_a_full_disk_takes_a_failed_start_back_later` |
| 2. A Home resume started an agent after the stop | `reserve` asks for the phase under the sessions lock, right before the session gets its place. Once the daemon is stopping, the answer is `Invalid` "the daemon is stopping". | `a_home_resume_starts_nothing_once_the_daemon_stops` |
| 3. A second resume left an incarnation open | `ResumeThread` closes the incarnation that the store has, not the one in the list. | `a_second_resume_closes_what_a_failed_one_began` |
| 4. No check ran if a folder above could be entered but not listed | `checks::files::folder_at` walks from `/`, follows no link, and opens the folders on the way only to enter them. Only the last one must be readable. The slots and `config::Checkout::open` both use it. | `a_folder_on_the_way_needs_only_to_be_entered`. `a_walk_from_the_root_follows_no_link` guards what it refuses; I didn't see that one fail. |
| 5. A superseded run took its closing fingerprint | A run that is replaced during its first fingerprint ends at once: the runner does that since #103. The case left was a run whose first fingerprint is done and whose start waits for `Edit`. The book marks it when the newer run is accepted, so it never starts, and no fingerprint is taken for it. | `a_run_replaced_before_its_start_is_stored_never_starts`. `a_run_replaced_during_its_first_fingerprint_takes_no_other` covers the runner's part. I didn't see that one fail, because `atrium-checks` was not mine to change. |
| 6. No test proved the cleanup after a restart | The restart test also looks at the store and at `SubscribeInbox`. | `a_restart_finishes_taking_back_a_failed_start` |

**Changed order on one connection.** A `ResumeThread` no longer blocks the connection it came on. A `Shutdown` that is sent right after it, without waiting for its answer, used to stop the new session. Now it can get `NotRunning`, and the session goes on. The contract promises no order here, and the app waits for the answer.

### CI's failure

`an_overdue_cleanup_is_ended` failed on both systems. The test was wrong. Its fake git holds the deletion of a branch by the text `update-ref -d`. #70 changed that call to `update-ref --no-deref -d`. CI builds the merge with `dev`, so nothing was held there, and the creation ended before the test could cancel its cleanup. The fake git now accepts options in between. With the old text the test fails here too.

### What #99 and #103 changed for the daemon

- **A stop waits for the git of a dropped fingerprint.** The runner now drops the call when a run is cancelled. Git goes on in a task of its own, which ends it and clears its row. `checks::stop_all` waits for these tasks. Test: `a_stop_waits_for_the_git_of_a_dropped_fingerprint`.
- **`Recorder::confirm`** no longer looks at the cancel, because the runner does. Its comment says what is left: a stop, and 8 s.
- **A pause during the first fingerprint** sends the run back to the queue. It starts over in another task, so the book forgets the old one. Otherwise the run's own fingerprint would be refused. Test: `a_run_paused_during_its_first_fingerprint_starts_over`.
- **`may_start` is asked again for a running run** after a pause. Draining no longer holds such a run, or it would never end. Test: `a_started_run_goes_on_after_a_pause_while_the_daemon_drains`.

### Git after a crash on macOS

`s13_killed_during_check_commit_and_terminal` failed every time on a Mac whose `git` is Apple's `/usr/bin/git`. The test was right. That program replaces itself with the git of the developer tools right after its start, so its row named a program that no longer ran. After a crash the next start would not have ended that git, and would have blocked the worktree and its root.

Checks already had the answer: the row follows the process. This is now in `blocks/follow.rs`, and `blocks::Recorder` does it for git and for checks. Git gets its first look after 100 ms, so most calls of git cost nothing more. Tests: `the_row_of_git_names_the_program_it_runs_now` (written for both systems, run on macOS), and the one above. Both fail when git isn't followed.

What stays:
- If the daemon dies before the first look, the row still names the old program. The next start then blocks, as it does for any process it can't be sure of. It never kills a wrong one.
- Terminals are not followed. A shell would be looked at once a second for as long as it is open.
- The full answer is `KernelId` in `atrium-host` (contract §3.5, #69, PR 108), which has no code yet. When it comes, `follow` must copy `kernel_id` from the old record, or it can go. The two tests that compare a row with `identify` must then leave that field out.

### Time limits in the tests

The library tests now wait as long as those of `tests/common` (`SOON`, 60 s). A stop gets 30 s (`STOPS`). That has to stay well below the daemon's own 60 s, or a stop that only ends by its limit would pass.

### What I ran

macOS 27, Apple's git 2.54.0, on a busy machine, one test file at a time. The code is that of `a8c8b371`.

- `cargo fmt -p atrium-daemon -- --check`, `git diff --check`, and clippy `-p atrium-daemon --all-targets --locked -- -D warnings`: clean.
- The library's modules `blocks`, `checks`, `sessions`, `workspaces`, `git_ops`, `worktrees`: 88 passed, 0 failed.
- `m2s1_recovery` 20, `m2s1_checks` 26, `m2s1_sessions` 10, `m2s1_git` 34: all passed.
- `m2s1_workspaces` 26 and `m2s1_worktrees` 27: all pass, but not every time, see below.

**Open: two tests with about 1,000 worktrees can fail on a slow disk.** They are `discovery_counts_overflow_and_oversize_without_truncation` and `req2_discovery_up_to_cap_with_default_base`. `AddWorkspace` stores each worktree by itself and has 8 s for everything. When the disk is slow it answers `DeadlineExceeded`. I ran `m2s1_worktrees` five times with and five times without the change to git's rows, in turns. The second test failed in 3 and in 2 of them, in the same few minutes, so that change is not the cause. A user with that many worktrees could see it too. To store them together, `atrium-core` needs a new call, so I changed neither the code nor the limit.

**Not checked:**
- Linux. There the walk opens folders with `O_PATH`, on macOS with `O_SEARCH`. I only read the Linux line.
- git 2.39, and the full suites, which a later task runs.

**Next round:** issue #68 (the marks, and `ProcessRecorder::start`). Its code is in PR 137, in review. The brief for the daemon is the section "What the daemon must do" of its handoff, `issue68-ownership-marks.md` on `agent/opus/issue68-ownership-marks`. Nothing here builds on it or stands in for it.

## Fourth review of A and B

**Admission and publication (1–3).** A long operation decides under Edit before writing its intent. Only an admitted command can write a row. A client waiting for an answer gets a store error directly. If the deadline already returned success, subscribers get the failure as the outcome. When even that write fails, the hub broadcasts the outcome without replacing the snapshot. A new worktree session uses stage C's empty title to keep the thread private until admission. It has one decision for both the creation and the session.

**Disk reads (4).** Discovery and filesystem reads use the same limit of 32 unfinished reads per process. Eight may belong to the same path. A command beyond either limit gets an immediate `Busy` explaining the pending reads. The thread owns its place until the read ends, even after the client, deadline or runtime goes away. This leaves room for other folders when one path hangs. Paths on the same volume can have different keys. Calls without a path share one key. The test `stalled_reads_and_probes_share_a_bound` holds real threads at barriers and checks the refusal over the socket.

**Blocks and refresh (5 and 7).** A worktree operation records its scan once. If the store accepts a block while full, the daemon remembers the corresponding end and saves it before allowing acknowledgement. Recovery reconstructs that end from any intent still on disk. Refresh checks the lock paths first, without Git, even if another part of refresh will refuse the command. Only `NotFound` lifts a block. This includes a missing parent and can include an unmounted volume. Git still enforces a lock if it reappears.

**Registration (6).** A probe closes its recorder to new intents and waits for both outstanding recordings and process rows. A verified process whose row cannot be cleared within the command deadline triggers a stop. Recovery accounts for any remaining row. See `a_probe_waits_for_the_intent_and_its_clear`, `a_stuck_clear_ends_the_daemon` and `stalled_probe_releases_registration`. A store that does not return from the intent itself can still hold registration. Dropping that future would lose the process ID. The command deadline and the daemon's stop limit still apply.

**Serialized sizes and cleanup (8 and 9).** Stage B's handoff lists the input and output checks and the three subprocess barriers. No check or session runner changed in this round.

## How to use the shared parts

**A command**
- Run it through `run_command(inner, |inner, until| …)`. It answers by `until` and keeps the work alive if the client leaves. Pass the same `until` to everything the command waits for, and call `available` before a late change.
- Edit: `inner.ws.edit_until(inner, until)`. The deadline and a stop end the wait.
- Use `commands::run_decided` for a long operation. Call `decision.accept(inner, answer)` under Edit immediately before the first write. On error, `decision.needs_outcome` decides whether subscribers also need an end. Start work only after storing and posting the intent.
- Use `disk_at(path, stop, until, work)` when the folder is known and `disk(stop, until, work)` otherwise. The work only reads and owns no daemon lock or `Inner`. The thread can outlive the wait and the runtime. Use `worktrees::change` for changes that must finish before releasing a root.
- Git: `git_read(inner)`, with `stop_token()` as the cancel and `op: None`. Name the checkout where the process runs, whatever it is for: `worktrees::in_main` for one in the main checkout. After a cancel: `git_ops::late_context`.
- A text with a meaning (a path, a name, a message to commit) has its limit in `fits`, which counts JSON. `cut` is only for what is shown.
- Keep `git_ops::track` alive through the outcome of a background operation.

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
- What may be recorded: while Running everything, while Draining what the daemon waits for, while Stopping only who holds a root, for its cleanup. After `stop_all` nothing. A process that was recorded just before can still be started, see stage B's handoff.

**Config**
- `config::current(inner, &ws, &root, until)`, called without Edit. It returns Edit and the bytes it read, with their trust decided under that Edit.

**Start order:** processes, operations, runs, worktrees, lock files, logs, discovery, then checks may run.

## How the daemon stops

Sessions, workspaces and terminals are told at the same time, so the whole stop takes as long as the slowest one.

1. As soon as the phase is Stopping (`request_stop` calls `workspaces::stop_now`), the stop token ends every wait, disk look and short read of a command. The answer is `Busy` "Daemon stopping". Every operation is cancelled at the same moment, because closing the connections can take 2 s more.
2. Each operation cleans up and stores its outcome. Checks are interrupted, and the git of their fingerprints is waited for.
3. When all have ended, or the time is over, `closed` is set. No process is recorded after it, also not one whose recording is under way: each asks for it last.
4. At the same moment `cleanup_token()` is cancelled. It ends the daemon's own overdue cleanups. Then the stop waits for Edit, at most 1 s, so that a refused record is gone.

| Limit | Value |
|---|---|
| `workspaces::stop_all` | 60 s: the write ends (7), `atrium-git` cleans up (8 + 7), the daemon cleans up or looks again (8 + 7), `atrium-git` checks a branch it deleted (8 + 7), storing (8). It was 8 s, which cut off a slow `merge --abort`. |
| `sessions::stop_all` | 17 s, as before |
| `Daemon::stopped`, for the last holder of the state | 2 s |
| The runtime's own end | None. It waits for its blocking threads, as on `dev`: exports, service jobs, changes of the disk. |

`atrium-git` makes the context of its own cleanups, so the daemon can't cancel those. Each ends by itself within 8 + 7 s.

The limit is only used up by git that ignores its signals or by a disk that hangs. Past it, the stored intents are left to the next start.

- **The lock:** `stopped` lets go of it if everything ended in time. If an operation overran the 60 s, it still holds the state, and the lock goes when the process ends.
- **A hanging look at the disk** of the daemon's own doesn't keep the process, because its thread isn't the runtime's. A snapshot read of `atrium-git`, or a change, that hangs still does.
- **60 s is no limit for the whole end.** Draining has none, and neither have the export and a hanging change. The review lists the other waits that add up.
- **Who waits for the daemon:** the app answers after 45 s (`REPLACE_LIMIT`) and goes on waiting. The systemd and launchd files set no stop timeout, so the system's own applies. I know them as 90 s for systemd and 20 s for launchd, and checked neither here. A launchd stop could then kill the daemon during a very slow cleanup. The next start handles that like a crash.

## Integration work: findings of stage A's second review

| Finding | Judgement | Change |
|---|---|---|
| 1. `RootWrite::acquire` waited a fresh 8 s for Edit, and the others had no Edit wait with a deadline | Valid | `edit_until`, used by `acquire`, `dispatch`, `config::current`, `registration::add` and all of stage B's commands. `PreparePush` and `PrepareMerge` didn't pass their deadline on at all. |
| 2. The waits ignored a stop | Valid | `before` and `disk` take the stop token, and so do the waits for the registration, the root and Edit. An operation that waited for its root is `Interrupted{cleaned: true}`, whichever of its two cancels comes first. |
| 2, in stage B | Valid, and worse than described | Stage B looked at the disk on the runtime's threads, and for lock files under Edit, once even under the hub's lock. One disk that hangs could have stopped the whole daemon. These looks now go through `disk`, outside Edit. |
| 3. Stored worktrees were counted as omitted | Valid | A stored worktree is never counted, also when its update wasn't stored. |

Also done:
- `stop_all`'s limit (above).
- `discovery::git_error` gives `Busy` "Daemon stopping" for a process refused or cancelled by a stop, before it looks at the blocks.

`create_leaf` and `remove_empty_leaf` of `atrium-git` are synchronous and change the disk, so they run on a blocking thread and are waited for, while the root's lock is held. The third review found that discovery's probe and registration still waited without an end. That is done too, but `atrium-git` itself still looks at paths on the thread that polls it.

## Integration round 2: the stages together

### One rule for a folder

**What is at a checkout's path** is decided by `worktrees::git_dir` alone, for git operations, sessions and checks. Stage C had a second check, `owner`, which is gone. The user is told which it is: the folder is gone, was replaced, isn't one that git knows, belongs to another repository, or is another worktree of this one.

**Whether it is the folder that Atrium made** is decided by `worktrees::leaf` alone: the `LeafId`, and the folder's birth against the time of its record. It now tells `Replaced` from `Unsure` (no birth time, or a folder that is older than its record). What to do in doubt depends on what is at stake:

| Who asks | `Replaced` | `Unsure` |
|---|---|---|
| Removal, recovery, cleanup of a failed creation | Nothing is deleted | Nothing is deleted, and the message says why Atrium can't tell |
| A session, a check (`made_again`) | Refused | Goes on. Git has this folder as the worktree, and nothing of the user's is deleted. So worktrees work on a file system without birth times. |

During a run, the folder is compared with the one the run was accepted for (`Folder::is`): its inode, its git directory, and that it wasn't born later. An earlier birth proves nothing, because macOS moves it back with the modification time.

`Replaced` by its birth is only as good as the 5 min 8 s that a creation is assumed to need at most. Finding 16 of Astra's review says that a slow creation can take longer. Such a worktree now gets no session or check either, not only no removal. Whoever fixes 16 fixes both, because there is one function.

### Waits that a stop didn't end

`create_rule`, the launch of a session in a worktree, `may_start` and `checks::logs::output` use `edit_until`. `edit` stays where something must be stored whatever happens: `updated` and `settle` (checks), the blocks, the ends of creations and operations.

### Other things that two stages did twice, or didn't agree on

- **The disk.** Stage C looked at folders on the runtime's threads, three times under `Edit`. All its looks now go through `disk`, before `Edit` is taken: `enqueue`, `may_start`, the start of a run, the last look before each process (with the slot), the fingerprint, the start of a session, opening a stored log. The folder is looked at again right before each process, so nothing is lost by looking before `Edit`.
- **A session's wait for its new worktree** ended after 5 min 8 s, but a creation may take about twice that. It waits `worktrees::CREATED_WITHIN` now, which is made of stage B's own limits.
- **Two stop tokens.** The checks had their own, cancelled later than the daemon's. There is only `stop_token()` now.
- **Two questions for "is it ready".** `RunChecks` uses `worktrees::ready`, so it answers `Busy` while a worktree is being created or removed. It was `Precondition`.
- **Git contexts made by hand** in two places use `git_ops::context`.

### What the stages expected of each other

Each was checked by reading the code. All are met, and the lists are gone from the handoffs:
- `config::current` returns the bytes with their trust decided under the `Edit` it returns.
- `stop_all` ends the runs, within its 60 s. `recover` keeps its order.
- A saved or discovered worktree keeps `checks` and `threads`. `trees_changed` fires for every update and removal.
- Lifting a block wakes the runner, also when a lock file has gone.
- A creation for a session posts `Creating` after the title is stored. The caller gets the starting thread. A removal looks for sessions, runs, terminals, operations and processes under `Edit`.
- The recorder lets a run go on while the daemon drains.

## Shared changes of the integration work

- First round: `lib.rs` (`request_stop` calls `workspaces::stop_now`). Its `run_to_end` is gone again, and `main.rs` is as on `dev`.
- Round 2: `commands.rs` (`create_rule`).
- The third review's rework: in stage B's handoff.
- Round 4 changed `commands.rs` for the admission response and for passing the planned creation, `sessions.rs` for `start_in` and its launch, and `hub.rs` for broadcasting an outcome when the store fails. `blocks.rs` handles the recorder and acknowledgement. `workspaces.rs` and its config, registration and discovery modules share the disk limit and the worktree summary builder. Stage B supplies the creation plan, pending ends and the live session check. The shared test change exposes the workspace test options to the worktree tests. No changes to `lib.rs`, `main.rs`, the server, checks or the stage C tests.

## Tests

See "Verification" for what was run.

| Test | Promise |
|---|---|
| `an_expired_command_waits_for_nothing`, `an_expired_command_doesnt_wait_for_edit` | One deadline for all waits of a command |
| `a_root_is_let_go_at_the_deadline_while_edit_is_held` | `RootWrite::acquire` |
| `a_stop_ends_every_wait_of_a_command` | Edit, registration, root, disk, the record of a process. `edit` goes on waiting. |
| `a_stop_leaves_a_look_at_the_disk_that_hangs` | Command, daemon and runtime end while the look still hangs |
| `a_stop_interrupts_an_operation_that_waits_for_its_root` | Its outcome |
| `a_stop_is_bounded_and_closes_at_its_end`, `a_stop_waits_for_a_slow_cleanup` | `stop_all` |
| `a_probe_that_a_stop_refused_says_so` | `git_error` |
| `a_stored_tree_whose_update_found_the_disk_full_isnt_omitted` | Finding 3 |
| `a_refresh_doesnt_undo_a_commit_that_ended_meanwhile`, `a_stop_cancels_a_short_read` | The two gaps that stage B's handoff named |
| Round 2: `the_refusal_of_a_folder_says_what_is_there` | `git_dir`, and each of its messages |
| `a_folder_is_atriums_only_if_it_was_born_with_its_record` (extended), `without_birth_times_a_folder_is_used_but_not_removed` (Linux only, with `/proc`) | `Replaced` and `Unsure`, for a removal and for a session |
| `a_folder_that_another_one_replaces_is_no_place` (extended), `a_folder_born_later_is_another_one`, `a_worktree_made_again_during_a_run_gets_no_further_check` | Sessions and checks use the rule |
| `a_stop_ends_the_waits_for_the_edit`, `a_stop_ends_a_start_that_waits_for_the_edit` | `may_start`, `create_rule`, `output`, and the launch |

Without a test: that a look at the disk is off the runtime and outside Edit in each of stage B's and C's places, and how long a session waits for its worktree. No test can make a local disk hang there. `SetWorktreeBase`, `CreateWorktree`, `RemoveWorktree` and `RefreshWorktree` wait for Edit with `edit_until` after their reads, which was checked by reading.

## Verification

### Fourth review

I ran the daemon suite on Linux with eight build jobs, locked and offline. Formatting, the whitespace check and all-target daemon Clippy with warnings denied passed. The sandbox reports another owner for the filesystem root and the parent of the user homes. S7 rejects these ancestors before it creates a worktree. Some tests then fail on missing files or time out waiting for a hook.

| Daemon suite | Passed | Failed | Ignored |
|---|---:|---:|---:|
| Unchanged `bb5aa96b` | 352 | 24 | 34 |
| Reworked A and B | 361 | 24 | 34 |
| Reworked A and B with the owner fixture | 385 | 0 | 34 |

The two sandbox runs failed the same tests. In a disposable copy I linked a fixture that reports root ownership only for the two ancestor directory identities. It preserves permissions and the owners of the test directories. All 24 passed there. The ignored tests belong to adversarial, streams and terminal work. After sharing the fixture setup for two library tests and making their temporary paths canonical, I repeated the library runs. [Stage B's handoff](M2S1-07a-b.md) lists the mutation results. The host run, macOS and Git 2.39 remain with the orchestrator.

The two library failures were `worktrees::tests::a_cancelled_creation_makes_nothing_and_a_late_registration_isnt_ours` and `worktrees::tests::an_overdue_cleanup_is_ended`. Recovery failed in `s7_crash_at_each_create_and_remove_step`. Sessions failed in `start_thread_in_new_worktree`. The other 20 were in `m2s1_worktrees`.

- `a_branch_that_cant_be_read_is_not_absent`
- `a_branch_that_couldnt_be_taken_back_is_shown_and_its_lock_blocks`
- `a_deleted_folder_is_missing_until_git_forgets_it`
- `a_merged_branch_that_couldnt_be_deleted_is_not_called_unmerged`
- `a_removal_is_refused_while_a_read_runs_in_the_worktree`
- `a_stop_takes_back_a_half_made_worktree`
- `changes_base_cannot_authorize_deletion`
- `creation_follows_only_a_trusted_config`
- `lookup_error_keeps_record`
- `req2_discovery_up_to_cap_with_default_base`
- `s14_oversized_inputs_are_refused_not_truncated`
- `s18_set_worktree_base`
- `s7_a_folder_made_again_at_the_same_path_is_never_removed`
- `s7_create_and_remove_owned_worktree`
- `s7_only_the_worktree_that_atrium_registered_is_removed`
- `s7_removal_refused_while_live`
- `s7_replaced_folder_is_refused_before_removal`
- `s7_unsafe_ancestors_are_refused`
- `s9_no_content_read_without_user_action`
- `the_lock_of_a_crashed_creation_blocks_and_others_are_still_cleaned`

### Earlier rounds

After the rework of the third review (Linux, Rust 1.99.1):
- `cargo fmt --all -- --check`, `git diff --check` and clippy `-p atrium-daemon --all-targets -- -D warnings`: clean.
- All `atrium-daemon` tests: 366 passed, 0 failed, 34 ignored. The ignored ones belong to other tasks: `m2s1_adversarial` 15, `m2s1_streams` 12, `m2s1_terminals` 7. After that run only three lines of `m2s1_git.rs` changed, for clippy.
- On the final code, 4 copies at once: the unit tests, `m2s1_git`, `m2s1_worktrees`, `m2s1_workspaces`, `m2s1_recovery`, `m2s1_checks` and `m2s1_sessions`. No failure.

Defects put back one at a time in a copy, since deleted:
- The third review's rework: 33, and each makes a test fail (stage B's handoff).
- Round 2: 18, of which 17 make a test fail. For one of them, the last look's comparison of the folder, a test had to be added first. Not caught: the last look's question whether the run was cancelled, because the runner asks again right before it starts the process.
- Before: 21 for the first integration round, 29 for the rework of stage B. Stage B's and stage C's handoffs list their own.

## Decisions of stage A

- A root must be spelled canonically. Refused: a symlink to a checkout, a folder inside a root, duplicate paths or common directories, home, `/`, and Atrium's data, runtime and slots folders.
- A workspace needs at least one root when it is created. Removing the last one leaves it empty. Without a name it gets that of its first root's folder.
- Registration is final once it is stored. If storing what was discovered then fails, the daemon posts what was stored, counts the rest as omitted and stops.
- With a full disk the daemon starts and shows what is stored.
- Trust belongs to the bytes that were read. A failed read never gives trust.
- Discovery never runs `status`, filters or hooks.
- A slot block also protects its workspace and the removal of each of its roots.

## Known limits

- **What is open of Astra's third review** (above). It reproduced removals and a commit that hit a replaced checkout, so the rules described here don't yet keep all that S3, S5 and S7 promise.
- **A folder that was deleted and made again** is known by when it was born. Not seen: one made again within about 5 minutes of the creation, with the same inode (#68). On a file system without birth times Atrium removes no worktree. Stage B's handoff has the details.
- The subscription never merges updates (`Keep`). A queue above 8 MiB closes the connection until M2S1-07b's work on `conn.rs`.
- Stage C's known limits are in its handoff.

## Still to run

| What | Where |
|---|---|
| The daemon's tests and clippy | macOS |
| `m2s1_git`, `m2s1_worktrees`, `m2s1_recovery`, `m2s1_workspaces` | git 2.39. The tests here only fake the version check. |
| `s13_killed_during_check_commit_and_terminal` with a terminal opened over the socket | After M2S1-07b. It runs now with a process row in the terminal's place. |

## For M2S1-07b

- `terminals::recover` runs after `workspaces::recover` and posts the state that it stored. Process rows of terminals are already handled by `blocks::recover`.
- `terminals::stop_all` runs at the same time as the other two.
- `checks::logs::output` is what `OpenCheckOutput` needs. Pass it the command's `until`. See stage C's handoff.
