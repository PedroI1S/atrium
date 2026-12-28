# M2S1-09-client review, round 1

Reviewer: Claude Opus 5.5 (read-only) · Commit: `d76ca25e` · Diff: `origin/dev...HEAD`

**Verdict: request changes.** 2 High, 3 Medium and 6 Low findings.

I found no way to bypass the S16 check on Linux. The blockers are two M1 regressions and missing proof for the security boundary.

## Findings

### 1. High: the app can't stay connected to the daemon on `dev`
**Where:** `app/src-tauri/src/bridge.rs:276`, `crates/atrium-client/src/state.rs:713-718`

- **Cause:** `Bridge::attach` now always subscribes to workspaces. A refused subscription is treated as a protocol violation, which ends the connection. Today's daemon refuses it: `crates/atrium-daemon/src/workspaces.rs` answers `not implemented yet (M2S1-07a)`.
- **Scenario:** merge this before M2S1-07a and start the app. Every attach ends in `Failed`, so M1's chat stops working. "Try again" fails the same way.
- **Proven with the real daemon:** without the subscription the state is `Connected`. With it, it is `Failed { "the daemon broke the protocol: workspace subscription refused or malformed" }`, and the same after `reconnect()`.
- **Breaks:** nothing in §3.4 makes a refused request a broken protocol, and M1's behaviour regresses. The handoff doesn't mention it.
- **Fix:** on a `CommandResult` error, keep the connection, leave workspaces unsynced and retry on the next connection. Only a malformed `Ok` should be a violation. Add a test that the inbox and threads still work after a refusal.

### 2. High: once the old daemon has exited, replacement can never succeed
**Where:** `app/src-tauri/src/upgrade.rs:122-141` and `184-196`, `bridge.rs` `replace`

- **Cause:** `replace` needs a held lock and reconnects only on success. M1 treated "already gone" as success and reconnected.
- **Scenario A (Linux):** the user picks "Restart when 1 running turn finishes" and the turn lasts over 45 s.
  - `replace` gives up with "the older daemon is still running" and doesn't reconnect.
  - The daemon then exits, but the banner stays. Each click on "Restart it" says "Atrium couldn't verify its daemon".
  - That banner has no "Try again", so only restarting the app helps.
- **Scenario B (macOS interim, protocol 2):** the user quits the daemon as asked. The state stays `Incompatible`, and each click repeats "Please quit the older Atrium daemon (pid …)".
- **Proven:**
  - Linux, protocols 4 and 2, old daemon dead: three clicks gave three errors and 0 daemon starts. A plain `reconnect()` then started the daemon.
  - macOS arm, emulated: same message after the quit.
  - The 45 s timeout itself I only read.
- **Breaks:** S16, "The app waits for the lock to be released". M1's test `a_daemon_that_already_exited_is_reported_as_gone` was deleted with no replacement.
- **Fix:**
  - If the pinned process is gone (`signal(0)` gives `ESRCH`) or the lock is free, signal nothing, reconnect and return `Ok`.
  - After a `WhenIdle` timeout, keep watching the lock and reconnect when it is released.
  - On macOS, reconnect when the lock is free.
  - Test all three cases.

### 3. Medium: terminal input is refused after 4 queued frames, not 256 KiB
**Where:** `crates/atrium-client/src/connection.rs:409`, `state.rs:899-918`

- **Cause:** the channel holds `256 KiB / 64 KiB = 4` frames of any size, shared by all terminals and windows.
- **Scenario:** a burst of key repeats or mouse reports before the writer task runs. The fifth byte is refused with `Busy`.
- **Proven:** six 1-byte inputs in a row gave ok ×4, then refused ×2. In bursts of 2,000, 1,708 were refused with no gap, 6 with a 20 µs gap and 0 with 100 µs.
- **Also:** one `input()` over 64 KiB, such as a 100 KiB paste, is refused whole with `TooLarge`. Neither `client.ts` nor the client splits it.
- **Breaks:** S10, "Input is queued up to `TERMINAL_INPUT_QUEUE_BYTES`".
- **Fix:** count queued bytes per stream, and split large input into frames in order.

### 4. Medium: no test proves that the process is pinned
**Where:** `crates/atrium-host/tests/m2s1_daemon_peer.rs:244-252`, `crates/atrium-host/src/peer.rs:867` and `939`

- **Proven:** all tests still pass with the final `verify_pidfd_alive` removed (H1), and with `SO_PEERPIDFD` replaced by the forbidden `pidfd_open(pid)` (H2).
- **Why:** `s16_peer_exiting_before_inspection_is_refused` passes only because `/proc/<pid>` no longer exists. It never covers a reused pid.
- **Breaks:** S16's Test row "a peer that exits between accept and inspection (pid reused) is refused", and "no `pidfd_open` fallback".
- **Fix:** move the body into a function taking the pidfd and the pid. Unit-test it with the pidfd of an exited child and the pid of a live, valid one. For H2, test a process that has exited but whose socket is still open, through the same seam.

### 5. Medium: no test shows the app refusing an unverified daemon on first connect
**Where:** `app/src-tauri/tests/m2s1_bridge.rs`, `upgrade.rs:76`, `connection.rs:269`, `bridge.rs:225-232`

- **Proven:** with `verify` treating every check failure as the interim case for development installs, and the Linux missing-pid guard removed (A10+A17), all 141 tests pass. An app that accepts any process on its socket would be green.
- **Also surviving:** A10 alone, and A18 (an `own_install` failure falling back to an unchecked client).
- **Why:** the first-connect refusals tested through the bridge are all lock mismatches. The client's tests use stub callbacks.
- **Breaks:** S16's "On failure: no command is sent", as a tested promise.
- **Fix:** through `Bridge::start_for_install`, connect to a writable `atriumd` and to a copy outside the root, each with a valid held lock. Expect no `Hello`, the S16 message and a live process. Add a client test where the check returns `pid: None` on Linux.

### 6. Low: a detach overtakes input that was already accepted
**Where:** `crates/atrium-client/src/connection.rs:488-520`, `state.rs:930`

- **Scenario:** `input("exit\n")` returns `Ok` and the view then closes. `DetachStream` is written first, so by §3.4 the daemon drops the input frame with no notice.
- **Proven:** the peer read the detach, then the input. `CloseTerminal` uses the same lane (read only).
- **Breaks:** S10, "never silently".
- **Fix:** write a stream's queued input before its detach or close.

### 7. Low: other Rust protections have no test that fails without them
- **A5**, `upgrade.rs:138`: the lock identity check in `replace`. For protocol 2 it is the last identity check before the signal, and only protocol 4 is tested with a changed lock.
- **A3**, `upgrade.rs:160`: binding the fresh peer to the original one.
- **A12**, `app/src-tauri/src/streams.rs:27`: acknowledging before the webview consumes the bytes, which removes the 4 MiB bound.
- **A13**, `state.rs:861`: the 64-stream limit.

**Fix:** one test for each.

### 8. Low: most of the new frontend state and stream code is untested
**Where:** `app/src/daemon/reduce.ts:86-115`, `client.ts`

Seven mutants pass all 21 tests (T1–T7 below). Four control mutants were caught, so the harness works. §5 sets the history limits and S14 bounds the wire.

**Fix:** extend the two test files to cover T1–T7.

### 9. Low: `ATRIUM_DAEMON` now starts a daemon that the app then refuses
**Where:** `app/src-tauri/src/bridge.rs:314-320` (read only)

S16 accepts only `<app's folder>/atriumd`, so on Linux a debug build using the override starts a daemon and then refuses it.

**Fix:** remove the override, or refuse it up front with a clear error.

### 10. Low: the reason for a failed check is thrown away
**Where:** `upgrade.rs:70` and `79`

Every `PeerError` becomes the same message and nothing is logged. With umask 002, `target/debug` is group-writable, so the app refuses its own daemon with no hint why.

**Fix:** keep S16's window text and log the reason.

### 11. Low: the handoff leaves out things the next reader needs
It omits findings 1 and 2, the `ATRIUM_DAEMON` effect and the removal of M1's `stop_old_daemon` tests. It also says the suites exercise "exit before inspection" without saying that the pidfd isn't what refuses it.

**Fix:** update it.

## The seven points

1. **S16 on Linux:** correct as read.
   - The order is uid, `SO_PEERPIDFD`, then `/proc/<pid>/exe` opened and `fstat`ed, shape and folders, exe re-check, and pidfd liveness.
   - The check repeats after the greeting. Replacement checks a fresh connection before its `Hello`.
   - The protocol 2 signal goes only through the kept pidfd.
   - No build type or path skips the check. An `own_install` failure is refused.
   - After the last check, only a same-user `exec` or file rewrite remains, which S16 accepts.
   - The gaps are in proof (4, 5, 7) and in replacement (2).
2. **macOS interim rule:** nothing beyond S16 is allowed, and `MACOS_DAEMON_CHECK` stays false. It is stricter for a stable install, which it refuses. I found no compile errors. Scenario 2B is the problem.
3. **Streams:**
   - Input is tied to the window's generation, and tokens aren't reused across reconnects.
   - Terminals survive `needs_resync`.
   - Output is bounded at 4 MiB per stream and closes with `Lagged`.
   - I saw no lock held across an await and no deadlock. Binary data stays raw.
   - Problems: 3 and 6.
4. **Frontend:** command names, arguments, the header and payloads match Rust. History is bounded in the code. Tests are thin (8).
5. **M1 regressions:** 1, 2 and 9. The `socket.rs` change is legitimate, because its old bytes are now a valid stream frame.
6. **Tests:**
   - `s16_peer_exiting_before_inspection_is_refused` doesn't test what its row says.
   - `s16_lock_file_naming_another_process_doesnt_help` can't fail because of the lock, since its callback always refuses. The bridge tests cover part of that row.
   - I found no unbounded wait. Six copies at once, five rounds, gave 30/30 passes for each of `m2s1_daemon_peer`, `m2s1_bridge`, `m2s1_client` and `socket`.
7. **Scope:** only owned paths and the brief changed. I found no contract deviation beyond the findings. The handoff is incomplete (11).

## What I ran

All runs used copies, with toolchain 1.99.1 and `--offline`. Baselines passed.

| Mutant | Result |
|---|---|
| H1 no final pidfd liveness check | **survived** |
| H2 `pidfd_open` instead of `SO_PEERPIDFD` | **survived** |
| H3 folder owner/mode · H4 executable owner/mode · H5 folder name · H6 stable root · H7 literal "(deleted)" name · H8 mode of the path on disk | killed |
| H9 uid comparison (needs a second user) · H10 final exe re-check (needs a race) | survived |
| A1 lock identity at handshake · A2 lock not held · A6 no lock wait · A7 stable protocol 2 signal · A8 greeting pid · A9 second check | killed |
| A11 token ownership · A14 and A16 window close · A15 read-only check output | killed |
| A3, A5, A10, A12, A13, A17, A18, A10+A17 | **survived** |
| A4 pidfd re-check before replace (nearly equivalent to the identity check) | survived |
| T1 check-run limit · T2 `workspace_removed` keeps worktrees · T3 wrong ack count · T4 early frames never acked · T5 detach does nothing · T6 git-op limit across worktrees · T7 `block_removed` ignored | **survived** |
| 4 frontend controls | killed |

- **Probes:** the real daemon with the subscription, a dead old daemon, input bursts, and detach order.
- **macOS arms:** I swapped the cfgs so the new code compiled on Linux. The interim tests passed and clippy was clean with `-D warnings`. This isn't a Mac build: Apple's APIs and the rest of the macOS code weren't compiled.

**Only read:** the 45 s timeout, the `ATRIUM_DAEMON` effect, `CloseTerminal` ordering, Tauri's raw IPC path and the CSP. I didn't run a live webview, a foreign-owned binary or real pid reuse.

## Already on `dev`, not made worse here

- The M1 comment in `replace_daemon` said the client's backoff keeps trying after `Incompatible`. It doesn't: the client waits for `reconnect()`. So M1 also needed another click after a long turn, but that click worked. Finding 2 is the new part.

**Cleanup:** my copies and `/home/rodrigo/.t-review-09` are deleted, and none of my processes are running. The worktree is clean at `d76ca25e`.
