# issue78-start-again review, round 1 (Neon)

## Verdict

**approve** — no findings.

## Findings

None.

## Already on dev

1. **`spawn_detached_wait` mistakes a pre-existing stale socket file for the new daemon being ready** ([lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L348-L378)): `spawn_detached_wait` checks `ready.exists()` after `cmd.spawn()`. While an ending (or crashed) daemon's socket file is still on disk, the first loop iteration sees `ready.exists() == true` and returns `Ok(pid)` immediately, before the newly spawned `atriumd` has acquired `InstanceLock` or bound the socket. Explicitly out of scope in the brief (`## Not here`); this change works around the symptom in the client rather than adding or worsening it.
2. **`extend_provider_path` runs before `InstanceLock::acquire`** ([main.rs](../../../crates/atrium-daemon/src/main.rs#L56-L69), [lib.rs](../../../crates/atrium-daemon/src/lib.rs#L1120-L1126)): A redundant `atriumd` spawns the user's login shell (`$SHELL -ilc`, bounded by `LOGIN_SHELL_PATH_TIMEOUT = 2 s`) before discovering the instance lock is held and exiting. This is already on `dev`; with the extra starts on attempts 5, 7, and 11, a daemon that takes longer than 1.25 s to bind on a cold start can trigger up to three extra bounded login-shell probes before exiting on the lock, which is harmless (each shell runs in its own killed-on-drop process group).

## Checked and fine

1. **Every point of "What must hold"** ([brief](../../../docs/agents/briefs/issue78-start-again.md#L14-L18), [connection.rs](../../../crates/atrium-client/src/connection.rs#L74-L90), [connection.rs](../../../crates/atrium-client/src/connection.rs#L236-L278)):
   - `starts(attempt)` returns `true` on attempts `1, 5, 7, 11, 21, 41, 61, …` (`attempt % 20 == 1 || [5, 7, 11].contains(&attempt)`). Whenever `connect` returns `Ended::Unreachable` and the previous start returned `Ok(())` or a transient `Err`, `run` continues incrementing `attempt` and calls `start_daemon` again on that schedule regardless of the hook's earlier answer.
   - Gaps between starts (waits between attempts only) grow strictly up to attempt 21 (`0.75 s`, `1.8 s`, `4.0 s`, `10.0 s`) and settle at every 20 attempts (`20.0 s`) from attempt 21 onward, matching prior behavior.
   - Non-transient errors — including `ErrorKind::InvalidInput` — still fail `is_transient_start_error`, transition to `ConnectionState::Failed { message }`, and block on `request(&mut control, &shared).await` until `Control::Reconnect` or `Control::Shutdown`.
   - `backoff`, `is_transient_start_error`, `one_line_failure`, and `Ended::Unreachable`-only gating are unchanged.

2. **Safety of extra `atriumd` starts** ([lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L13-L18), [lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L135-L248), [lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L1153-L1240), [lib.rs](../../../crates/atrium-daemon/src/lib.rs#L1120-L1268)):
   - **Lock & socket file:** `InstanceLock::acquire` opens `daemon.lock` without truncation and calls non-blocking `flock`; a losing daemon returns `AlreadyRunning` without modifying the lock file or unlinking `paths.socket`. Stale socket unlinking (`acquire`), binding (`server::bind`), and cleanup (`InstanceLock::drop`) all occur strictly while holding the exclusive lock.
   - **Store & login service:** `SqliteStore::open` and `commands::reconcile_service` both run after `InstanceLock::acquire`; a losing `atriumd` never opens SQLite or touches the login service.
   - **Log:** `open_private_log` opens `atriumd.log` with `O_APPEND`; each losing daemon appends a single `atriumd: another daemon is already running ...` line.
   - **No spurious `Failed`:** If a losing daemon exits within `startup_wait` (500 ms), `read_new_log_tail` returns the last 5 lines including `"another daemon is already running"` (pre-bind startup warnings in `Daemon::start` emit at most 3 lines, so they cannot push it out of the tail), which `is_transient_start_error` treats as transient; if `paths.socket` already exists, `spawn_detached_wait` returns `Ok` (and `is_transient_start_error` also passes when `socket.exists()`).
   - **Client blocking:** Each extra `start_daemon_hook` call blocks `connection::run` on `spawn_blocking` for < 10 ms when `paths.socket` exists, or up to 500 ms (`startup_wait`) during a slow cold start before `paths.socket` appears — the same 500 ms bound attempt 1 already had.

3. **Claim that the hook often answers `Ok` while an ending daemon still holds the lock** ([server.rs](../../../crates/atrium-daemon/src/server.rs#L101-L110), [lib.rs](../../../crates/atrium-daemon/src/lib.rs#L1260-L1325), [lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L13-L18), [lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L372-L375), [bridge.rs](../../../app/src-tauri/src/bridge.rs#L411-L432)):
   - Verified: `server::serve` drops `listener` (stopping accepts without unlinking the socket file), then drains connections (up to `FINISH_PATIENCE = 2 s`), stops sessions and terminals, and only unlinks `paths.socket` and releases `flock` when `Inner._lock` drops in `Daemon::stopped`. During that entire window `paths.socket` exists on disk, so `spawn_detached_wait` sees `ready.exists() == true` right after `spawn()` and returns `Ok(pid)` immediately, while the spawned `atriumd` exits on `AlreadyRunning` moments later.

4. **All callers of `start_daemon`** ([bridge.rs](../../../app/src-tauri/src/bridge.rs#L445-L452), [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L696-L715), [m2s1_bridge.rs](../../../app/src-tauri/tests/m2s1_bridge.rs#L124-L160), [socket.rs](../../../crates/atrium-client/tests/socket.rs#L487-L524), [start_refusal.rs](../../../crates/atrium-daemon/tests/start_refusal.rs#L165-L320)):
   - `Bridge`/`Upgrade` do not assume a fixed retry interval; `Upgrade::replace` uses `replace_hello` directly without calling `start_daemon`, and `m2s1_bridge.rs`'s `Old::reconnected` checks `starts() > 0` (all `assert_eq!(old.starts(), 0)` cases never hit `Unreachable`).
   - `nothing_listening_calls_the_start_hook_once_and_connects_when_it_can` binds the socket right after `attempt >= 3` (leaving a 600 ms margin before attempt 5) and reads `calls` right after `starts.recv()` on reconnect (leaving a 750 ms margin before attempt 5), well within existing timing margins in `socket.rs`.
   - Existing tests in `start_refusal.rs` shut down right after `attempt >= 3` (600 ms before attempt 5) or bind immediately after attempt 1's refusal.

5. **Tests** ([connection.rs](../../../crates/atrium-client/src/connection.rs#L780-L802), [socket.rs](../../../crates/atrium-client/tests/socket.rs#L530-L564), [start_refusal.rs](../../../crates/atrium-daemon/tests/start_refusal.rs#L326-L377)):
   - `the_start_hook_runs_again_soon_and_ever_later`: deterministic unit test checking exact attempts and cumulative backoff through attempt 61; fails without the fix.
   - `a_start_that_met_an_ending_daemon_is_soon_repeated`: tests the full `Client` over a real Unix socket with a stale socket file for both `Ok(())` and `"another daemon is already running"`, verifies the second start arrives within `soon` (10 s; fails without the fix since attempt 21 is at 16.55 s), connects, and asserts `calls == 2` (1.8 s margin before attempt 7). Portable across Linux and macOS; spawns no processes.
   - `a_daemon_that_met_an_ending_one_is_soon_started_again`: tests the real `atriumd` via `spawn_detached_wait` against a held `InstanceLock` and an existing socket file, waits up to 10 s for `"already running"` in `atriumd.log` before dropping `lock`, and asserts a second hook call arrives within 5 s (cannot pass without the fix: even at the 10 s worst case, 10 s + 5 s < 16.55 s). `Once::call_once` ensures only the first hook call spawns `atriumd` while `lock` is held, and `lock` is dropped only after `atriumd` has logged `"already running"` on its exit path, so no daemon can be left running on Linux or macOS.

6. **Comments, brief, handoff, and owned paths** ([connection.rs](../../../crates/atrium-client/src/connection.rs#L72-L90), [brief](../../../docs/agents/briefs/issue78-start-again.md), [handoff](../../../docs/agents/handoffs/issue78-start-again.md)):
   - All timings (`0.75 s`, `2.55 s`, `6.55 s`, `16.55 s`, `36.55 s`, `56.55 s`) and maximum gaps (`4 s` in the first `6.5 s`, `10 s` up to attempt 21, `20 s` after) match `backoff` (`50, 100, 200, 400, 800, 1000, …` ms) and `starts` exactly.
   - Diff touches only the brief and the brief's owned paths.

