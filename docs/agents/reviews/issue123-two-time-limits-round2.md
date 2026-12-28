# issue123-two-time-limits review, round 2 (Neon)

## Verdict
**request changes**

## Findings

1. **`Harness::still_runs` treats `identify(pid)` returning `Ok(None)` or `Err(...)` as "still running", so a reused PID can still fail the test** — [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L819-L831)
   - **Concrete case:** `still_runs` evaluates:
     ```rust
     !matches!(process_state(pid), None | Some(b'Z'))
         && !matches!(identify(pid), Ok(Some(process)) if process.pgid != group)
     ```
     This returns `true` (failing `assert!(!h.still_runs(&pid))` at lines 333, 1462, and 2272) in two PID-reuse cases even after the check's descendant is dead and reaped:
     1. *Short-lived reused PID:* another concurrent process (e.g. a short-lived `sh`/`sleep` from one of the 15 parallel test runs) reuses `pid`, is alive when `process_state(pid)` runs (returning `Some(b'S')` — on macOS `process_state` spawns `/bin/ps`, making the gap milliseconds wide), and exits before `identify(pid)` runs. `identify(pid)` returns `Ok(None)`, so `!matches!(Ok(None), Ok(Some(_)) if ...)` is `true` and `still_runs` reports a dead process as still running.
     2. *Foreign-user reused PID:* a process owned by another user (e.g. `root` or a system daemon) reuses `pid`. `process_state(pid)` succeeds (both `/proc/<pid>/stat` and `/bin/ps` are readable across users), while `identify(pid)` fails with `Err(PermissionDenied)` (`readlink("/proc/<pid>/exe")` on Linux / `proc_pidpath` on macOS). `!matches!(Err(_), Ok(Some(_)) if ...)` is `true`, so `still_runs` spuriously returns `true`.
     This also differs from the handoff's description ("A pid counts only if its process is in the check's group").
   - **Fix:** Replace the two checks with:
     ```rust
     matches!(identify(pid), Ok(Some(process)) if process.pgid == group)
     ```
     `identify(pid)` already returns `Ok(None)` for dead processes and zombies on both Linux (`first.is_dead()`) and macOS (`first.status == MACOS_SZOMB`), returns `Ok(Some(process))` with `process.pgid == group` whenever the test's own descendant is actually still alive, and returns `false` for all reused-PID cases (other group, other user, or already exited) without spawning `/bin/ps` on macOS. (`process_state` remains used by `Recorder::clear`, so this introduces no unused-code warning.)

## Already on dev
- [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L696-L698) (`Recorder::clear`) and [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L2189-L2191) (`dropped_runtime_terminates_child_and_keeps_recovery_record`): inspect raw `identity.pid` via `process_state` / `/proc/{pid}` without checking identity/start time.

## Checked and fine
- **Round 1 Finding 1 (`Daemons` & `is_daemon_of`)** — [start_refusal.rs](../../../crates/atrium-daemon/tests/start_refusal.rs#L73-L140): `is_daemon_of` requires either an exact `ProcessIdentity` match in the test's private `paths.lock` or `listener(&paths.socket) == Ok(Some(process.pid))` bracketed by matching `identify(pid)` calls; `Daemons::hook` polls up to `SOON` for slow `env` children, exits immediately on `Ok(None)` (e.g. under defects (j)/(k)), and cannot signal any process that is not this test's own daemon. `listener` runs only inside `tokio::task::spawn_blocking` (`connection.rs:279`), where `Builder::new_current_thread().enable_io().build()?.block_on(...)` does not nest an entered runtime.
- **Round 1 Finding 2 (`grace_after` & status order)** — [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L330-L345), [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L616-L709), [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L2360-L2398): `intent_at <= spawned_at <= confirm_at <= ended_at` holds in `runner.rs` (including if `deadline` fires before `confirm`'s future finishes, since `confirm_at` is set synchronously when `confirm` is called). Rejecting spawns taking `>= CHECK_KILL_GRACE / 2` (2.5 s) keeps defects (u) and (v) strictly below `CHECK_KILL_GRACE` at `timeout_s = 3, 6, 12`, and checking `row.results[0].status` before computing `grace` prevents masking early failures.
- **Round 1 Finding 3 (`OnceLock::wait`)** — [start_refusal.rs](../../../crates/atrium-daemon/tests/start_refusal.rs#L445-L486): `connection.set(client.connection())` runs synchronously immediately after `Client::start`, so `seen.wait()` cannot deadlock and eliminates the race. Error message matches handoff defect (m).
- **Round 1 Finding 4 (`drain::gone` & `drain::answer`)** — [round5.rs](../../../crates/atrium-git/tests/round5.rs#L278-L322): fully switched to monotonic `std::time::Instant` (`before` updated before each 10 ms poll while `/proc/<pid>` exists, so `ended <= T_reap` always holds and `ended.elapsed() >= drain_wait`). Immune to wall-clock jumps, handles zombies (`/proc/<pid>` stays until `runner.rs` reaps) and PID reuse (falls back to `(answer, None)` and retries), and catches defects (q)–(s) with the named messages.
- **Round 1 Finding 5 & Linux cleanup (`InFolder`, `WRITERS`, `Try`)** — [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L1964-L2045) and [round5.rs](../../../crates/atrium-git/tests/round5.rs#L222-L270): writers now live 60 s against `WRITERS = 20 s` (40 s margin for defect (y)); `InFolder` drops before `Temp`, filters `/proc/<numeric>/cwd == canonicalize(h.temp.0)` (unique per-try folder, `ENOENT` on zombies), kills only processes inside that folder, and cleans up on early panic. `Try` never signals any process, drops `hooks/hold` and waits for `/proc/*/cmdline` (which already carries `hooks/hold` from `setsid` before `exec` and clears on zombie) to disappear before removing `held`/`ending` and before `Fixture` drops. Both Linux-only sections type-check by eye without warnings.
- **Owned paths & handoff** — only owned paths (plus the brief and round 1 review) differ from `origin/dev`; no product code changed; handoff numbers, defect messages, and caveats match the code (aside from `Harness::still_runs` in Finding 1).
