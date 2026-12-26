# issue123-two-time-limits review, round 3 (Neon)

## Verdict
**request changes**

## Findings

1. **`is_unreaped` is blind to a mid-exit unreaped child (regressing `dev`) and still spuriously fails on a reused PID that becomes a zombie** — [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L600-L606) (called from `Recorder::clear` at [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L705) and `dropped_runtime_terminates_child_and_keeps_recovery_record` at [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L2207))
   - **Concrete case 1 (blind spot for an unreaped child):**
     ```rust
     fn is_unreaped(identity: &ProcessIdentity) -> bool {
         matches!(identify(identity.pid), Ok(Some(now)) if now.start_time == identity.start_time)
             || process_state(identity.pid) == Some(b'Z')
     }
     ```
     If `supervise::terminate` or `ChildGuard::drop` sends `SIGKILL` and returns without reaping the child, `is_unreaped` runs immediately while the child is still in kernel teardown:
     - On Linux, during `do_exit()` between `exit_mm()` (`PF_EXITING` set and `/proc/<pid>/exe` returning `ENOENT`) and `exit_notify()` (state becoming `'Z'`), `identify(identity.pid)` returns `Ok(None)` ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1405-L1417): `Err(NotFound)` with `PF_EXITING` and `num_threads <= 1` maps to `ExeVerdict::NoProcess`), while `process_state(identity.pid)` reads `/proc/<pid>/stat` as `Some(b'R')` or `Some(b'D')`, not `Some(b'Z')`. `is_unreaped` returns `false` and `assert!(!is_unreaped(&identity), "child must be reaped")` passes even though the child was never reaped.
     - On macOS, the same window exists in `exit1_internal`: once `MACOS_PROC_FLAG_INEXIT` is set and `p_textvp` is torn down (`proc_pidpath` returns `NotFound`), `identify` returns `Ok(None)` ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1052-L1088)), while `process_state` sees a non-`Z` state before `MACOS_SZOMB` (or `None` during `proc_refdrain`).
     - On `dev`, `Recorder::clear` checked `process_state(identity.pid) == None` and `dropped_runtime_terminates_child_and_keeps_recovery_record` checked `!Path::new("/proc/{pid}").exists()`, both of which caught a mid-exit unreaped child.
   - **Concrete case 2 (reused-PID zombie flake, including after `identify` disproves ownership):**
     After the check's child is properly reaped, if another process (such as a sibling run in `xargs -P 16`) reuses `identity.pid` and is briefly a zombie, `identify` returns `Ok(None)` and `process_state` returns `Some(b'Z')`, spuriously failing `"child must be reaped"`. Worse, even when `identify(identity.pid)` returns `Ok(Some(other))` with `other.start_time != identity.start_time` (already proving the PID belongs to another process), the `||` still calls `process_state(identity.pid)` (spawning `/bin/ps` on macOS); if `other` becomes a zombie before `process_state` reads it, `is_unreaped` spuriously returns `true`.
   - **Fix:**
     - **Linux (`#[cfg(target_os = "linux")]`):** read `/proc/{}/stat` directly (treating `NotFound`/`ESRCH` as `false` and panicking on other I/O errors as `process_state` does), parse field 22 (`starttime`, i.e., `stat.rsplit_once(") ").unwrap().1.split_whitespace().nth(19).unwrap().parse::<u64>().unwrap()`, matching [supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1303-L1325)), and return `start_time == identity.start_time`. `/proc/<pid>/stat` exists for live, mid-exit (`PF_EXITING`), and zombie (`Z`) processes and disappears only when reaped, so one read eliminates both the mid-exit blind spot and every reused-PID false positive without `unsafe`. (Linux `process_state` can be deleted.)
     - **macOS (`#[cfg(target_os = "macos")]`):** `match identify(identity.pid)` so `Ok(Some(now)) => now.start_time == identity.start_time` (never spawning `/bin/ps` when a different live process holds the PID) and `Err(_) => false`; only on `Ok(None)` invoke `/bin/ps -o ppid=,stat= -p <pid>` and return `true` only if `ppid == std::process::id()` and `stat.starts_with('Z') || stat.contains('E')` (`E` is BSD/macOS `ps`'s `P_WEXIT` "trying to exit" flag). Update the round-2 rework note in [issue123-two-time-limits.md](../../../docs/agents/handoffs/issue123-two-time-limits.md#L39) accordingly.

## Already on dev
None remaining in the changed files (both items listed under "Already on dev" in round 2 were moved into round 3's `is_unreaped` change above).

## Checked and fine
- **Round 2 Finding 1 (`Harness::still_runs`)** — [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L825-L840): fixed cleanly with `matches!(identify(pid), Ok(Some(process)) if process.pgid == group)`. Dead processes, zombies, foreign-user reused PIDs, and same-user reused PIDs in other groups all return `false`; living single-threaded `/bin/sh` and `sleep` descendants in the check's group return `true` on both Linux and macOS. `expect("the recorder has the check's identity")` fails loudly if called before `confirm`.
- **Anti-blindness probe in `cancel_and_shutdown_run_while_confirm_hangs`** — [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L1456-L1476): `h.running(1).await` waits for `Recorder::confirm` to be entered synchronously (while its async body still hangs on `never` and `events` remains `["intent"]`), ensuring `identities` is populated before `still_runs(&child)` runs, and `wait_until(|| h.still_runs(&child)).await` verifies `still_runs` sees the live `sleep 60` child before `end_run` cancels/shuts down the check.
- **Linux compilation & imports** — removing `Path::new(...)` at [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L2207) leaves `Path` still used at [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L536); all types and `#[cfg]` items in `git diff d241574c HEAD` match cleanly on both Linux and macOS.
- **Raw PID audit & scope** — `git diff d241574c HEAD` touches only [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs) and [issue123-two-time-limits.md](../../../docs/agents/handoffs/issue123-two-time-limits.md); `git diff --stat origin/dev...HEAD` remains strictly within owned paths with zero product changes; `round5.rs::drain::gone` ([round5.rs](../../../crates/atrium-git/tests/round5.rs#L286)) is indeed the only other raw-PID `/proc/<pid>` check across the six test files and safely retries on PID reuse.
