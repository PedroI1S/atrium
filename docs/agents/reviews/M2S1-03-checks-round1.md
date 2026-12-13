<!-- Reviewer: Claude Opus 5.5, read-only. Round 1 = agent/sol/M2S1-03-checks 89d737d. 2026-12-13. -->

# M2S1-03-checks review, round 1

Reviewed at HEAD 89d737d. Only `crates/atrium-checks/**` and the handoff were covered.

## Verdict
**request changes.** The parser, snapshot, process environment, log limits and normal run path are sound. Clippy is clean, all 47 tests pass, and the integration suite also passed 8 of 8 runs under heavy CPU load.

Three Major defects reproduced in a scratch copy:
- A race between `Hold` and cancel or shutdown loses the cancel, or hangs `shutdown` forever.
- The output drain has no real time limit, so a detached process can hold a run and its slot and block shutdown.
- When one run's store write fails, unrelated runs are abandoned as `Running`.

There are also Minor findings on S8, S13, the parser and the tests, plus four Nits.

## Findings

**1. Major: a `Hold` racing with `cancel` or `shutdown` loses the cancel or hangs shutdown.**
- **Where:** `crates/atrium-checks/src/runner.rs:369-386`
- **Problem:** `execute` checks `!token.is_cancelled()` before it takes the state lock. Suppose `cancel()` or `shutdown()` holds the lock at that moment:
  - It finds the run in `active`, cancels its token and releases the lock.
  - The Hold branch then puts the run back in the queue and adds it to `held`.
  - Nothing schedules it again. `shutdown` has already cleared `held` and doesn't raise `generation`.
- **Effect:** `cancel` returned `true`, but the run stays `Queued` until the next `wake`. `shutdown` waits forever for the queue to empty. Superseding through `starting` (lines 205-217) has the same window.
- **Reproduced:** with `may_start` returning `Hold` as the other call arrived, three runs on the unmodified code each gave 11 failures (hung shutdowns plus lost cancels) within 32 tries.
- **Cause confirmed:** adding `&& !token.is_cancelled()` to the `held.insert` condition inside the lock gave 0 failures in 3,000 tries.
- **Fix:** re-check the token under the lock and don't hold a cancelled run. Add a stress test.

**2. Major: the final output drain is unbounded, so a detached process can hang a run and shutdown.**
- **Where:** `runner.rs:665-675`
- **Problem:** `timeout_at` polls the read before the deadline, so while data is always ready the 100 ms limit never fires. This loop also ignores the cancel token. A process that left the group with `setsid` and still holds the pipe can keep it full.
- **Reproduced:** the check started 4 `setsid … cat /dev/zero` writers and exited 0. `sink.output` took 20 µs per call.
  - Release build: not finished after 8 s, `cancel` returned `true` with no effect, and `shutdown(ZERO)` hadn't returned after 3 s.
  - One writer with a 100 µs sink took 6.3 s.
  - Other combinations finished in 0.4 to 2.4 s, so it depends on the writer outpacing the reader.
- **Effect:** the check's timeout no longer applies, the slot leaks, and the daemon can't stop cleanly. The process row was already cleared.
- **Fix:** check `Instant::now() >= drain_deadline` on every iteration, and cap the bytes drained (one pipe capacity is enough once the group is dead).

**3. Major: a failed write in one run silently abandons other runs.**
- **Where:** `runner.rs:415-418`; the global flag is set at line 330.
- **Problem:** the contract's failure rule covers the run whose `updated` failed. Here, any other active run that reaches its next check while `paused` is set is released with no further `updated`, and `wake` doesn't bring it back.
- **Reproduced:** with two slots, run 1's write failed once. Run 2's first check passed and was stored, then run 2 vanished. After `wake()` its row was still `Running { position: 0 }` with `[Passed, Pending]`, and `cancel` returned `false`.
- **Also affected (from reading the code):** a run still in its first fingerprint is stored as `Running` and then dropped before starting anything.
- **Effect:** the row stays `Running` until the daemon restarts, which also blocks `RemoveRoot` and `RemoveWorktree`.
- **Not tested:** deleting this `paused` check leaves all 47 tests passing, so "starts nothing more until `wake`" is unproven for a second active run.
- **Fix:** have unaffected runs wait for `wake`, cancel or shutdown and then continue. Test with two slots.

**4. Minor: a partly written slot marker disables the slot permanently.**
- **Where:** `runner.rs:516-517`
- **Problem:** the marker is created with `create_new` and then written. A full disk, or a crash between the two steps, leaves an empty or short marker.
- **Reproduced:** with an empty marker, every later run ends in `Error { "invalid slot marker" }` until someone deletes the file by hand.
- **Fix:** write a temporary file and link it into place atomically. Remove the temporary file on error.

**5. Minor: the slot folder can't be created when the cache's parent folder is missing.**
- **Where:** `runner.rs:507`, `secure_dir` at `runner.rs:721`
- **Problem:** only the last path component is created. S8's macOS slots root is `~/Library/Caches/Atrium/atrium`, whose parent doesn't exist on a fresh install. `~/.cache` can also be missing on Linux.
- **Reproduced:** with a missing parent, the run ends in `Error { "No such file or directory" }`. Nothing in the daemon creates the folder today, and neither the contract nor the handoff assigns that to another task.
- **Fix:** create the missing parents at 0700, or state in the handoff that M2S1-07a must.

**6. Minor: `shutdown(grace)` doesn't shorten a stop that is already under way.**
- **Where:** `runner.rs:637-647`
- **Problem:** the grace is read once, when the stop begins.
- **Reproduced:** cancel a check that ignores SIGTERM, then call `shutdown(Duration::ZERO)` 200 ms later. It took 4.8 s.
- **Fix:** also wake the group wait when `shutdown_grace` is set, and recompute the deadline.

**7. Minor: a failed `confirm` leaves the command running for up to 5 s (S13).**
- **Where:** `runner.rs:613-616` and `633-663`
- **Problem:** S13 says "A failing `confirm` kills the group". Here the `Error` status takes the timeout path, with SIGTERM and then the full `CHECK_KILL_GRACE`. Requirement 7 grants that grace for timeouts only.
- **Reproduced:** a command with `trap '' TERM` ran for 5.0 s after `confirm` failed and did 50 loop iterations. The process had no recorded identity during that time.
- **Fix:** skip the grace and call `terminate(ZERO)` at once when `confirm` fails.

**8. Minor: quoted TOML keys bypass the refused `env` keys (requirement 2).**
- **Where:** `crates/atrium-checks/src/parser.rs:193-199`
- **Problem:** `PATH`, `HOME` and `SHELL` are matched exactly, and a key may contain `=`.
- **Reproduced:** `"PATH=/evil" = 'x'` parses. The check then ran with `PATH` set to `/evil=x`, so a first entry of `/evil:` would be searched first. `"HOME=/evil"` also parses and reaches the environment.
- **Related:** a NUL in a key parses, but the check fails at spawn with "nul byte found". A NUL in a value also fails at spawn.
- **Fix:** refuse env keys that are empty or contain `=` or NUL, and refuse NUL in env values and commands.

**9. Minor: config errors can point at the wrong line.**
- **Where:** `parser.rs:25-35`
- **Problem:** the line is the first one in the file whose key has the same name, whatever its table.
- **Reproduced:**
  - `[checks] base = 'true'` followed by `[worktree] base = 5` reports line 2 instead of line 5.
  - A bad `[checks.env] test` is reported on the check named `test`.
  - Errors in `[checks.prepare]` or `[checks.test]` tables have no line at all, because only `[key]` is matched.
- **Fix:** use the spans from `toml` (`Spanned`), or search within the right table.

**10. Minor: the no-follow flag is wrong on Linux arm64 (S8, S15).**
- **Where:** `runner.rs:714-720`
- **Problem:** `0x20000` is `O_NOFOLLOW` on x86_64. On aarch64 it is `O_LARGEFILE`, and `O_NOFOLLOW` is `0x8000` (checked in `libc` 0.2.191). There, a symlinked `.atrium-slot` would be followed and accepted. Log files stay safe because `create_new` refuses symlinks.
- **Not run:** I had no arm64 machine.
- **Fix:** use `libc::O_NOFOLLOW` and `libc::O_NONBLOCK`. Contract §2 allows `libc` in this crate.

**11. Minor: two slot tests pass with the behaviour broken.**
- **`workspace_queues_have_independent_slots`** (`tests/m2s1_checks.rs:859`): I made all workspaces share one set of slots and all 47 tests still passed. `running(2)` counts every process ever started, so runs executed one after the other satisfy it.
- **`s8_resize_while_running`** (`:336`, scenario at `:1293`): I made `set_slots` ignore any decrease and all 47 tests still passed. Both sleeps last 0.3 s, so run 3 gets slot 0 anyway.
- **Fix:** in the first, assert that both runs are active at once. In the second, make slot 1 free up first and assert that run 3 still waits for slot 0.

**12. Minor, Contract issue: `clear` is called after an unverified kill.**
- **Where:** `runner.rs:606-611`, with `atrium_host::supervise::spawn_group`
- **Problem:** `spawn_group` can fail after the process exists, if reading its identity fails or its group is wrong. It then sends SIGKILL without checking that the group emptied. The runner can't tell this from "never started", and calls `clear`. §3.5 allows `clear` "only after `terminate` returned a verified-empty group".
- **Not reproduced:** found by reading the code.
- **Fix:** `spawn_group` should report the two cases separately, so the runner can call `unverified` for the second. That needs a change request.

**13. Nit: `shutdown` can return before a cancelled queued run is stored.**
- **Where:** `runner.rs:250-260`
- **Problem:** `cancel` removes the run from the queue and releases the lock before `close_queued` raises `closing`. A `shutdown` in that gap sees nothing left and returns, and the row can stay `Queued`.
- **Fix:** raise `closing` under the same lock.

**14. Nit: check durations use the wall clock.**
- **Where:** `runner.rs:556` and `694`
- **Problem:** if the clock is set back during a check, `duration_ms` becomes 0. The tests that assert at least 190 ms and 5,900 ms would then fail.
- **Fix:** measure with `Instant`.

**15. Nit: non-UTF-8 paths are altered.**
- **Where:** `runner.rs:583-591`
- **Problem:** with a non-UTF-8 `XDG_CACHE_HOME`, `ATRIUM_SHARED_DIR` names a different folder from the slot that was checked. A non-UTF-8 `HOME` makes `${HOME}/x` expand to `/x`.
- **Fix:** build these values as `OsString`, or refuse the run.

**16. Nit: the handoff names a flag the code doesn't use.**
- **Where:** `docs/agents/handoffs/M2S1-03-checks.md:51`
- **Problem:** it says the `O_DIRECTORY` value is an untested macOS branch. The crate has no `O_DIRECTORY`; the second flag is `O_NONBLOCK`.

## Requirements

| Item | Status | Evidence |
|---|---|---|
| 1. Parse §3.7 | Partly met | Every fixture passes; wrong lines outside them (9) |
| 2. `env` errors | Not met | `req2_env_references_and_refused_keys` passes; bypass in 8 |
| 3. Sink order and failure rule | Partly met | `req3_*` pass for a single run; 3 |
| 4. FIFO and superseding | Partly met | `req4_*`, `refused_after_turn_run_supersedes_nothing`; race in 1 |
| 5. `prepare` as result 0 | Met | `req5_prepare_is_result_zero` |
| 6. Check process environment | Met | `runner.rs:560-597`; `req6_check_process_environment`, `inherited_environment_is_filtered_in_an_isolated_process` |
| 7. Timeout and cancel | Met | `req7_timeout_sigterm_then_sigkill`, four `*_descendant_*` tests; 6 and 7 concern other paths |
| 8. `changed_during_run` | Met | `req8_changed_during_run_from_fingerprints` |
| 9. S8, S13, S15 and sink order | Not met | 1 to 5, 7 |
| 10. Two runners apart | Met | `req10_two_runners_with_distinct_data_dirs` |
| S2 (runner's part) | Met | `s2_run_executes_its_snapshot`, `s2_hold_and_reject` |
| S8 | Partly met | Marker, symlink and owner refusals tested; 4, 5, 10, 11 |
| S13 (runner's part) | Partly met | Order and dropped futures tested; 7, 12 |
| S15 (runner's part) | Met | `s15_*`, `real_failed_log_write_sets_error_and_retains_counting` |

## Earlier findings
None (round 1).

## Checked and fine
- **Scope:** only `crates/atrium-checks` and the handoff changed for this task. Fixtures, `Cargo.toml` and public declarations are untouched. `Runner` gained only a private field.
- **Stubs:** none renamed, weakened or left ignored.
- **S2:** `atrium.toml` is never read again, and neither the slot folder nor any process is created before `may_start` allows it.
- **Process handling:** `intent` comes before the spawn, the exit code comes from `wait_exited`, and natural exit also goes through `terminate`. A dropped runtime kills the child and keeps its recovery row.
- **Output while stopping:** it is drained throughout the grace period.
- **`wait_group_exited` returning late** on a busy machine is what CR-29 documents, so it isn't a finding.
- **Logs:** head and tail limits, byte counts and the 0600 mode are right. Symlinks are refused.
- **Error messages:** all are cut at 256 bytes on a character boundary.
- **Queue limit:** runs waiting on the gate count, and a refused run supersedes nothing.
- **Shutdown wake-ups:** the `Notified` future is created before the state check, so none are lost there.
- **Other mutations:** the tests caught a lost stderr, following a marker symlink, a slot hash without the data dir, an ignored log error, and a failed write that doesn't pause the runner.
- **Handoff:** the 47-test count is right. I didn't repeat its two mutation checks.
- **Worktree:** unchanged by this review (`git status` clean). Nothing was run on macOS.
