# M2S1-07a review, stage C, round 1

**Reviewer:** GPT-6.3 Astra via Codex  
**Commit:** `b9387c2b94867c631e0b314c2356c5468c453195`  
**Base:** `5836e7bb`  
**Verdict:** **request changes**

I reproduced checks executing in an unrelated directory, queued checks surviving a change of trust or automatic-check settings, work starting after `DeadlineExceeded`, a stale inbox failure, and a check process surviving daemon shutdown.

## Findings

### 1. High — A check executes in a replaced worktree

`crates/atrium-daemon/src/checks.rs:174-195,277,320-331`  
`crates/atrium-daemon/src/checks/sink.rs:45-70,164-185,207-224`

`ready_tree` establishes that the hub considers the worktree ready. Nothing establishes that the directory at its recorded path is still that worktree. The runner tolerates a failed fingerprint and subsequently uses the pathname as its cwd.

**Reproduced.** In `review_wrong_tree`, I renamed a registered linked worktree and replaced its path with a symlink to an unrelated, empty, non-Git directory. `RunChecks` executed the trusted command there, created a marker and returned `Passed` with `changed_during_run: None`.

**Contract:** §3.5 binds the run to its `worktree_id` and `worktree_path`. S9 permits repository reads for the check the user requested. S13 associates the process and its blocks with that worktree.

**Fix.** Verify the target's identity independently of fingerprint success. Check the canonical directory, repository, linked-worktree registration and stored `LeafId` where available. Bind validation to the directory used at spawn, including subsequent checks in a run.

### 2. High — Re-trusting configuration during the first fingerprint lets the old queued run execute

`crates/atrium-daemon/src/checks/sink.rs:45-70,90-103`  
`crates/atrium-checks/src/runner.rs:435-464`

`may_start` checks trust once. The first fingerprint follows, potentially taking a minute, before the runner stores `Running`. The recorder checks blocks and readiness again but never checks trust.

**Reproduced.** In `review_retrust_fingerprint`, a Git clean filter held the first fingerprint. I trusted a different main-checkout configuration and observed `Queued` both before and after `TrustConfig`. Releasing the filter ran the original command and produced `Passed`.

The command came from a previously trusted snapshot. I found no way to substitute arbitrary edited configuration bytes into that snapshot.

**Contract:** S2 requires that “a re-trusted file rejects the queued run.”

**Fix.** Revalidate the frozen hash under `Edit` at the final queued-to-running transition. Coordinate this transition with trust changes and produce the specified rejection outcome. Preserve the snapshot of runs that have already started.

### 3. High — Turning automatic checks off leaves queued automatic checks executable

`crates/atrium-daemon/src/checks.rs:224-227,689-693`  
`crates/atrium-daemon/src/checks/sink.rs:52-70,90-102`

The setting is consulted when enqueueing. `may_start` discards the run ID, so it cannot distinguish an automatic run from a manual one when reconsidering held runs.

**Reproduced.** In `review_disable_auto`, I enabled automatic checks, held a completed turn's run behind a root block, waited for `Queued`, disabled automatic checks and acknowledged the block. The command ran and passed.

**Contract:** S2 says “Automatic runs need `auto_checks`” and “With `auto_checks` off, a `turn` setting behaves as manual.”

**Fix.** Consult the stored trigger and current workspace settings when admitting an automatic run, including the last transition before execution. Retire queued automatic runs when the setting is disabled.

### 4. High — Checks and sessions can start after their command has timed out

`crates/atrium-daemon/src/checks.rs:265-278`  
`crates/atrium-daemon/src/sessions.rs:276-280,305-329`  
`crates/atrium-daemon/src/workspaces.rs:310-320`

The deadline check preceding `insert_run` leaves an awaited store write before runner admission. Session launch similarly awaits `begin_incarnation`, `signal` and refresh after its last deadline check. Timing out the command's join handle leaves the underlying task running.

**Reproduced.** In `review_after_deadline` and `review_late_launch`, I stalled the SQLite writer at the appropriate operation until the socket returned `DeadlineExceeded`. After releasing the writer, the check created its marker and passed, or the scripted native adapter received a session start.

**Contract:** S14 requires “Past it, they are cancelled and the answer is `DeadlineExceeded`.”

**Fix.** Carry the absolute deadline and cancellation state through the final awaited writes. Drain submitted writes safely, then retire any committed reservation without launching if the deadline or stop intervened. Keep the separate asynchronous worktree-creation lifecycle for commands already accepted.

### 5. High — A newer verdict can clear a failure in SQLite while the inbox retains and announces it

`crates/atrium-daemon/src/checks.rs:428-464`  
`crates/atrium-daemon/src/lib.rs:691-699`

After `finish_run`, the daemon refreshes only the run's thread and members already flagged in the hub. A previous refresh can have fetched a failure from SQLite without having published it yet. The newer verdict then skips that thread.

**Reproduced.** In `review_lost_clear`, with two slots, I delayed the return of thread A's fetched failed verdict. A newer complete manual verdict cleared A in SQLite. The hub still showed A without a flag, so the newer refresh skipped it. Releasing the old read produced a failure notification and `ListInbox` showed “Checks failed: a” while `GetThread` had no failure.

This also affects two threads sharing a worktree and potentially pruning.

**Contract:** S12 requires that “any verdict clears `checks_failed` on that worktree's threads where it points to a lower seq.”

**Fix.** Refresh every affected member using the full membership set, ordered against in-flight refreshes. Alternatively, track dirty revisions through publication and retry failed reads. Avoid selecting affected threads from a potentially stale hub.

### 6. High — Session placement accepts a sibling worktree's Git directory and can miss a folder replacement

`crates/atrium-daemon/src/sessions/place.rs:148-189`

The linked-worktree test accepts any Git directory under the repository's `worktrees` directory. It does not establish that the Git directory points back to the requested worktree. Folder metadata is checked before an asynchronous discovery sequence.

**Reproduced twice.**

- `review_foreign_backlink` replaced a linked worktree with a directory containing a different linked worktree's `.git` file from the same repository. The scripted adapter received the replacement cwd.
- `review_swap_session_place_during_probe` replaced the checked directory with a symlink during discovery. Resolution returned a successful `Place`.

Resume uses the same resolver.

**Contract:** S1 defines the folder as the thread's worktree path. Requirement 4 requires the correct cwd, `folder`, `git_dirs` and `workspace_id`.

**Fix.** Verify the linked Git directory's backlink and registration against this precise worktree. Preserve directory identity across discovery and revalidate it before provider use. Apply the same check to resume.

### 7. High — A workspace session can launch after its thread was archived successfully

`crates/atrium-daemon/src/commands.rs:377-390,581-615`  
`crates/atrium-daemon/src/sessions.rs:273-296`

`start_thread` publishes the newly created thread before `launch` acquires `Edit` and reserves the session. Archive can therefore see a listed thread with no live session, archive it and return success. Launch subsequently reserves and starts it.

**Reproduced.** I held `Edit`, started a workspace thread, waited for its announcement, archived it successfully, then released `Edit`. The original start returned a successful incarnation for the hidden thread.

The underlying publication-before-reservation pattern exists in M1. Stage C introduces an extended, externally controllable wait in that interval.

**Contract:** M1 §6 requires archived threads to leave the live list. The brief requires “Persist, then publish, then act.” Archive must control the session belonging to the thread it removes.

**Fix.** Serialize archive and session reservation. Reserve before exposing a new thread, or recheck listing and archive state atomically with reservation after every wait. Apply the same protection to resume.

### 8. High — A stalled process confirmation defeats both check timeout and daemon stop

`crates/atrium-daemon/src/checks/sink.rs:227-233`  
`crates/atrium-daemon/src/checks.rs:703-709`  
`crates/atrium-checks/src/runner.rs:641-656`

The recorder forwards an unbounded confirmation future. The runner starts its timeout and observes cancellation only after confirmation returns.

**Reproduced.** I stalled the store at `ws_process_confirm` for a check with a one-second timeout, then forced daemon stop. `Daemon::stopped()` returned roughly ten seconds later with the identified child still alive. I released the stall and verified the child exited.

**Contract:** S13 requires a failing confirmation to kill the process group. The brief requires the daemon to end long operations within its bounds and store an honest outcome.

**Fix.** Bound confirmation and make stop interrupt the wait. Ensure the group is terminated before the daemon reports completion, while preserving the durable intent and ordering any late confirmation against cleanup. The underlying runner wait also needs attention in the dependency.

### 9. Medium — Repeated failures to store run endings make `CheckRunList` unbounded

`crates/atrium-daemon/src/checks.rs:285-300,371-382,495-511,689-693`  
`crates/atrium-daemon/src/checks/sink.rs:128-147`

A refused end leaves a durable `Running` row while the runner releases the slot. `room` counts only queued rows. `settle` wakes the runner even when storing an ending failed again, provided the general storage status remains writable. Changing settings also wakes it.

**Reproduced.** In `review_unbounded_list`, I failed only `ws_finish_run`, leaving other writes operational, and woke the runner through settings changes. One worktree with one slot returned **57 active rows**, already over the contract maximum of 56. Removing the fault allowed the remaining ends to settle.

**Contract:** §3.3 requires every active run in the list. S14 caps the list at `CHECK_RUNS_KEPT_PER_WORKTREE + MAX_QUEUED_RUNS_PER_WORKSPACE + MAX_RUNNER_SLOTS`.

**Fix.** Account for all durable unfinished rows when admitting work, including refused endings. Keep new starts suspended while the ending backlog cannot be stored. Truncating active rows would violate §3.3.

### 10. Medium — Stored log retrieval follows a symlinked run directory

`crates/atrium-daemon/src/checks/logs.rs:189-200`

`O_NOFOLLOW` applies to the final log component. The run directory can redirect the open elsewhere. The subsequent metadata test checks only that the target is a regular file.

**Reproduced.** In `review_linked_log_directory`, I created a finished run and replaced its log directory with a symlink to an unrelated directory containing `0.log`. The stage C output helper returned the foreign file.

**Contract:** S15 requires `O_NOFOLLOW`, mode 0600, and the stored log of the requested check.

**Fix.** Open and retain the trusted logs directory, walk run directories with descriptor-relative `O_DIRECTORY | O_NOFOLLOW`, then verify the opened file's ownership, mode, type and link count. Use equivalent descriptor-relative protection for pruning.

This concerns the implemented helper, independently of the pending 07b stream wiring.

### 11. Medium — Live output closes before completion is durable

`crates/atrium-daemon/src/checks/sink.rs:123-125`  
`crates/atrium-daemon/src/checks/logs.rs:150-187`

`state.output.follow` runs before the store update. When a check ends, it removes the live channel before the finished result is readable.

**Reproduced.** In `review_log_transition`, I held `Edit` during the completion update. The live receiver closed, but the stored result still said `Running`. A new `output` call returned `Precondition` claiming there was no output, despite the file containing the finished output.

The reverse ordering also exposes a live channel before its starting update succeeds.

**Contract:** S15 requires live output for running checks and stored output for finished checks. The brief requires persistence before publication.

**Fix.** Coordinate channel transitions with successful durable updates, keeping the live attachment valid until the stored completion is available. Recheck state when attachment races a transition.

### 12. Medium — Oversized semantic inputs return the wrong wire errors

`crates/atrium-daemon/src/checks.rs:174-204,218-228`

The initial validation checks selection count. Thread lookup and configuration decisions can precede validation of individual semantic input lengths.

**Reproduced.** In `review_invalid_thread_and_name`, a 5,000-byte `thread_id` returned `UnknownThread`. A 65-byte check name against an untrusted configuration returned `Untrusted`.

**Contract:** S14 requires “Over its cap, an input is refused with `Invalid`.”

**Fix.** Validate optional thread identifiers and every supplied check name before lookup, configuration reading or trust decisions. Add socket boundary tests with both valid and invalid underlying configuration.

### 13. Medium — Several concurrency tests use an observation that occurs before the condition they rely on

`crates/atrium-daemon/tests/m2s1_checks.rs:570-584`  
`crates/atrium-daemon/tests/m2s1_recovery.rs:141-169`  
`crates/atrium-daemon/src/sessions/place/tests.rs:105-118,135-142`

The full-storage test waits for `CheckStatus::Running`, which is stored before process intent and spawn. It then removes free space and assumes the shell has already started.

**Reproduced.** Adding a 350 ms scheduling delay before intent made `full_storage_holds_runs_and_keeps_their_ends` fail at line 581. The actual check status was a storage error where the test expected `Passed`.

**Read only.** The crash test's PID marker can precede durable confirmation, changing the expected recovery result. The placement tests use a 50 ms sleep and a 200 ms negative timeout that can succeed while their spawned task remains unscheduled.

**Contract:** The brief requires waiting for an event with a generous limit and forbids dependence on an idle machine.

**Fix.** Wait for the existing `ran` marker before simulating full storage, await the confirmed process row before killing the daemon in the verified-cleanup case, and use barriers to establish when placement is actually waiting.

### 14. Medium — The daemon tests do not establish two promised ordering properties

`crates/atrium-daemon/tests/m2s1_checks.rs:173-200,763-795`  
`crates/atrium-daemon/tests/m2s1_recovery.rs:543-564`

**Reproduced with mutants.** In the temporary copy, I disabled the store's verdict watermark comparison and moved discovery before the orphan-log sweep. All 16 enabled checks tests and all 13 enabled recovery tests passed with those changes present.

The recovery test observes the final state, which these two recovery orders can produce identically.

**Contract:** S12 explicitly requires the slow earlier failure after a newer pass and the restart-plus-pruning case. Requirement 6 specifies recovery order. The brief requires each safety promise to have a test that fails when its check is removed.

**Fix.** Add controlled two-slot, two-thread socket tests exercising reversed completion order, supersession, restart and pruning. Observe both stored and published state. Make discovery record whether orphan logs were already removed when discovery began.

## Bugs already on `dev`

I classified these by comparing the relevant implementation with local `dev` at `a81aa87af37c3993d551ea75dca46c04bc51e140`. Reproductions ran against the HEAD copy.

### D1. High — A validated build slot can be replaced before spawn

`crates/atrium-checks/src/runner.rs:430-439,582-605`

**Reproduced.** In `review_slot_swap`, I held the initial fingerprint, replaced the validated slot with a symlink to an unrelated directory, then released the fingerprint. A command touching `$ATRIUM_SHARED_DIR/ran` wrote into that directory and passed.

**Contract:** S8 requires rejection of a symlinked slot.

**Fix.** Preserve slot identity across fingerprinting and revalidate it at process admission. The runner's implementation predates stage C.

### D2. High — `ResumeThread` can exceed the command deadline

`crates/atrium-daemon/src/commands.rs:621-687`  
`crates/atrium-daemon/src/sessions.rs:222-231,299-300`

**Reproduced.** A scripted native adapter kept its events open after shutdown. Resume waited approximately 15 seconds and returned a successful second incarnation, exceeding the eight-second command deadline.

The teardown wait exists on `dev`. Stage C adds a possible `Edit` wait and passes `until: None`.

**Contract:** S14 requires every command to answer within `COMMAND_DEADLINE`.

**Fix.** Give workspace resume one absolute deadline covering teardown, store requests, reservation and launch. The handoff's estimate of an eight-second reader stall is too low.

### D3. High — An archived incarnation with no events can permanently prevent workspace removal

`crates/atrium-daemon/src/upkeep.rs:77-82`  
`crates/atrium-core/src/store/reader.rs:185-200`  
`crates/atrium-core/src/store/workspaces.rs:423-432`

**Reproduced.** In `review_archived_start_crash`, I staged an incarnation that began, was stopped and archived before its first event, then restarted. No thread was listed, but `RemoveWorkspace` kept returning `Busy` because an agent session was supposedly live.

The unfinished-incarnation query requires events. The fallback recovery path visits listed threads. Waiting for a new worktree makes this crash window particularly relevant.

**Contract:** S13 requires live sessions to prevent removal and says “Finished history never refuses.”

**Fix.** Recover unfinished zero-event incarnations, including archived ones, and close their durable session rows.

### D4. Medium — Failed session startup can leave a visible, unusable thread

`crates/atrium-daemon/src/commands.rs:581-615`  
`crates/atrium-daemon/src/upkeep.rs:77-82`

**Reproduced.** In `review_start_full_storage`, I made storage read-only after thread creation and before incarnation startup. Startup returned `StorageReadOnly`. Its compensating archive also failed, leaving a listed `Starting` thread with incarnation zero.

**Contract:** The brief says “A command whose store write fails changes nothing that a client can see.”

**Fix.** Make startup reservation and initial durable state atomic where possible. Otherwise delay publication and provide durable recovery of incomplete creation.

The runner's unbounded confirmation wait underlying finding 8 also exists on `dev`. Stage C exposes it through its recorder implementation.

## Answers to the nine review points

1. **What runs.** Main-checkout configuration, frozen snapshots, selection order and completed-turn filtering look correct. I found no execution of linked-worktree configuration bytes or automatic trigger from an incomplete turn. Findings 1–3 and D1 establish gaps between admission and execution concerning identity, trust, opt-out and slot validity. Environment construction otherwise matches the runner's intended expansion and reserved-variable handling.

2. **Verdicts and inbox.** The core transaction enforces the sequence watermark, latest completed turn, cross-thread clearing and pruning correctly on inspection. The daemon can publish an obsolete failure after the store cleared it. I cannot establish the promised once-only, correct-thread behavior because of finding 5.

3. **Durability and processes.** Normal persistence, verified cleanup, independent resource blocks, crash recovery, row-first pruning and orphan sweeping look coherent. Findings 8–11 prevent approval of the failure paths. The runner-refusal cleanup at `crates/atrium-daemon/src/checks.rs:342-344` also discards the `finish_run` result and any returned log directories. I inspected that path without reproducing it.

4. **Sessions.** The resolved cwd and gate fields normally agree. Careful, Normal and Trusted use `PermissionPolicy::Ask`, and workspace Home is refused. The creation wait has a deadline and observes cancellation. Findings 6–7 and D2–D4 cover the remaining replacement, archive, resume and recovery hazards. Actual creation remains dependent on B as documented.

5. **Locks and waits.** I found no cyclic lock dependency in the added code. Enqueueing under `Edit` is defensible because `Runner::enqueue` is synchronous and does not await sink callbacks. It preserves admission order by `seq`. The runner mutex can still be held during synchronous spawn, so the handoff's claim that enqueue never waits is stronger than warranted. The consequential unbounded waits are confirmation and session teardown. Background log unlinking can outlive stop and relies on the next sweep.

6. **Wire.** Normal check command dispatch, cancellation errors, selection and list ordering look consistent. Findings 4, 9 and 12 cover deadline, capacity and validation failures. Run updates normally persist before publication. Live output and initial session publication have separate ordering defects.

7. **M1.** I found no unintended change to ordinary Home cwd, preset, workspace fields or provider permission mapping. Every gate now protects the checks log directory, the intended S15 extension. The inherited startup and teardown problems remain.

8. **Tests.** The check fixtures generally isolate `HOME` and Git configuration correctly. I found timing-dependent tests and surviving ordering mutants in findings 13–14. The existing notification test mentioned in the handoff passed during my run.

9. **Scope and handoff.** The diff contains 17 files, 4,415 additions and 119 deletions. The shared wiring and helper refactor are relevant to this stage. No dependency, schema, contract or other crate changed. The handoff accurately describes the broad implementation, test counts and deferred work. Its safety and coverage conclusions need qualification by the reproduced findings.

## Expectations for the merge

The following are integration requirements, separate from the findings.

- **Stage B** must permit the closing fingerprint of an already running check while draining. It uses `ProcessOwner::Git { op: None, .. }` at `crates/atrium-daemon/src/checks/sink.rs:172-181`. Allowing only `CheckRun` leaves `draining_lets_a_run_start_its_next_check` unable to establish `Some(false)` at `crates/atrium-daemon/tests/m2s1_checks.rs:555`.
- **Stage B** must preserve check summaries, thread membership and tree-change notifications, wake held runs after block removal, and coordinate removal with session reservation under `Edit`. Creation admission also needs the originating command's absolute deadline.
- **Stage A's fixes** to `config::current` cannot by themselves establish the deadline guarantee across `insert_run`. The stop budget likewise cannot resolve an indefinitely pending process confirmation.
- **07b** needs access to both the output helper and its result type, a deadline covering the lookup, and the corrected file and attachment behavior in findings 10–11.

I excluded the explicitly deferred creation, commit, terminal and stream integration work, and the documented stage A defects, from the finding count.

## Verification

**Ran in the requested worktree**, with `CARGO_TARGET_DIR=target` and `CARGO_BUILD_JOBS=6`.

| Command | Result |
|---|---|
| `cargo clippy -p atrium-daemon --locked --offline --all-targets -- -D warnings` | Passed |
| `cargo test -p atrium-daemon --locked --offline --no-fail-fast` | 235 passed, 0 failed, 54 ignored |
| `git diff --check 5836e7bb..HEAD` | Clean |

**Ran in an archived HEAD copy under `/tmp`** the focused socket and unit reproducers described above, store stalls and fault injection, the process scheduling delay, and the two ordering mutants. I removed the temporary copy afterward. The original worktree remains clean.

**Read and inspected** the full diff, requested brief, both handoffs, specified contract sections, surrounding daemon code, checks runner and parser, store implementations, gate and adapter wiring, Git discovery and fingerprinting, and host supervision.

I did not run macOS, Git 2.39, the ignored integrations, the independent dependency suites, or the handoff's complete 41-mutant campaign.