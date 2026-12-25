# issue110-restart-keeps-wait review, round 2 (Neon)

## Verdict

**approve** — no findings. All three round 1 findings are cleanly fixed, the new logic and tests hold up across concurrent call/cancel/reconnect/shutdown interleavings, and the Linux-only code checks out.

## Findings

None.

## Already on dev

None.

## Checked and fine

- **Round 1 findings fixed:**
  1. **`Wait::cancelled: u64` vs. a boolean flag** ([upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L311-L316), [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L636-L666)): Recording `wait.cancelled = wait.next_turn()` in `cancel()` and gating `hand_over` on `call.turn >= wait.cancelled` is strictly better than a boolean flag cleared by `take_turn()`: a newer `replace` after `cancel()` cannot re-enable a pre-cancel call's `hand_over`, while a direct `cancel()` caller (owning `turn == wait.cancelled`) and any later `replace` (`turn > wait.cancelled`) can still hand over if overtaken, and any subsequent `cancel()` invalidates all prior turns.
  2. **Early drop of `(old, leaving)` and `wait.runs()` guard** ([upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L585-L586), [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L646-L654)): `drop((old, leaving))` releases `replace`'s references before `timeout` without affecting anything needed afterward—the wait task owns the sole remaining `Arc<Leaving>` (and its `Arc<Old>`, lock `File`, and `pin` clone), and NLL ends the earlier `leaving` closure's borrow of `old` before the drop. `take_turn` checks `wait.runs()` before upgrading `wait.leaving`, preventing resurrection of a finished wait.
  3. **Stale-refusal checks and `end_stale_wait`** ([upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L298-L304), [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L564-L569), [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L668-L675)): `take_turn`, `hand_over`, and `end_stale_wait` all check `leaving.is_current(client)` against the strictly monotonic `ConnectionVersion` under `self.waiting()`. Because `end_stale_wait` checks the currently stored `wait.leaving`'s own `refusal` (not the superseded caller's), it cannot abort a fresh wait that a newer call started for the current refusal; it also clears any stale wait before `hand_over` checks `!wait.runs()`.
- **Multi-call interleavings & concurrency:** Traced 2- and 3-call sequences (refused, failing in `stop`, failing in `released`, slow, overtaken between `superseded` and `wait_for_exit`, or returning `Next::Reconnect`) interleaved with daemon exit, reconnect, newer refusal, `cancel()`, and client shutdown. At most one wait runs at a time, no accepted stop is dropped while its refusal is still current, no stale/cancelled call reconnects, and lock ordering (`wait -> Client::Shared.state` and `pin -> Client::Shared.state`, with `Shared.state` a leaf lock and `wait`/`pin` never held together) is acyclic.
- **New and updated tests:** All tests in [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L1214-L1465) and [m2s1_bridge.rs](../../../app/src-tauri/tests/m2s1_bridge.rs#L656-L750) verify their stated invariants, fail under the mutations documented in [issue110-restart-keeps-wait.md](../../../docs/agents/handoffs/issue110-restart-keeps-wait.md), wait on events rather than wall-clock delays (safe on slow CI machines), and clean up clients, temp dirs, and child processes.
- **Linux-only code:** Checked `no_lock` ([upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L1330-L1336)) and `linux::a_request_that_fails_leaves_the_wait_before_it` ([upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L1735-L1762)) plus helper visibility across Linux vs. macOS: imports, `rustix` `fs` feature, `OFlags::PATH` on `/` (`flock` -> `EBADF`), `mpsc::Sender: Sync` on MSRV 1.99, `PROTOCOL_VERSION == 3` vs. test protocol `4`, `hello` skipping the closed failed connection, and `#[cfg(target_os = "macos")]` gating of `App::can_be_asked` all compile cleanly without dead-code warnings.
- **Scope, comments, brief, and handoff:** Only owned paths ([upgrade.rs](../../../app/src-tauri/src/upgrade.rs), [m2s1_bridge.rs](../../../app/src-tauri/tests/m2s1_bridge.rs), and [issue110-restart-keeps-wait.md](../../../docs/agents/handoffs/issue110-restart-keeps-wait.md)) were changed by the worker; `next`, `stop`, pins, lock checks, and user-facing messages are unchanged; comments and handoff counts/numbers match the code.
