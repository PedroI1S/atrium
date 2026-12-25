# issue79-daemon-gone-in-check review, round 1 (Neon)

## Verdict

**approve**

## Findings

None.

## Already on dev

None noted.

## Checked and fine

- **Brief requirements & S16 security:** [lib.rs](../../../crates/atrium-client/src/lib.rs#L62-L76), [connection.rs](../../../crates/atrium-client/src/connection.rs#L173-L180), and [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L93-L174) keep S16 fail-closed. No peer that fails either check can receive `Hello`, a subscription, or a command, nor publish `Connected` or `Incompatible`. `PeerError::OtherUser` and `PeerError::Unsupported` (outside the macOS dev interim rule) set `by_exit: false` and remain refused even if the peer closes. A peer that always fails with `Gone` hits `Ended::Unreachable` without resetting `attempt`, so backoff (`backoff(attempt)`) and `starts(attempt)` apply normally. The hostile-peer analysis in [issue79-daemon-gone-in-check.md](../../../docs/agents/handoffs/issue79-daemon-gone-in-check.md#L35-L40) accurately describes the trade-off.
- **Proof of exit/close:** [closes](../../../app/src-tauri/src/upgrade.rs#L138-L157) reads directly from the non-blocking `UnixStream` via `rustix::io::read` only after `examine` has failed (so the connection is always dropped afterward, even behind `BufReader` at the second check). It drains any unread peer data up to `EXIT_TIME` (200 ms, capping a flooding peer), accepts only `Ok(0)` or `Errno::CONNRESET` as proof, treats peer `SHUT_RD` and unexpected errors as `false`, and drops the connection on peer `SHUT_WR` without sending anything. [exited](../../../app/src-tauri/src/upgrade.rs#L161-L173) uses the `SO_PEERPIDFD`-backed `VerifiedDaemon::signal(0)` checking specifically for `ESRCH` on Linux (immune to PID reuse and valid even when a child keeps the socket open) and returns `false` on macOS until M2S1-18 (#11). Neither error text nor lock state alone is ever treated as proof.
- **Both checks, `replace_hello`, `Upgrade::replace`, and the pin:** Both checks in [connection.rs](../../../crates/atrium-client/src/connection.rs#L327) and [connection.rs](../../../crates/atrium-client/src/connection.rs#L380) map `CheckError::Gone` to `Ended::Unreachable` and `CheckError::Refused` to the unchanged `unverified` failure. `Upgrade::same_daemon` uses `verify()` (never `Gone`, no 200 ms wait), `replace_hello` maps `Ended::Unreachable` to `Err(unverified(&options.socket))`, and `Upgrade::replace` continues to decide exited daemons via `Upgrade::next` with the pin synchronized under `self.pin` after `Connecting` is published.
- **Linux-only code:** Checked `exited`, `Old::gone`, `same_daemon`, the `linux` test module in [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L1011-L1294), and the Linux assertion in [m2s1_bridge.rs](../../../app/src-tauri/tests/m2s1_bridge.rs#L268-L273) for types, borrows, trait bounds (`Sync` on `std::sync::mpsc::Sender` on Rust 1.99), imports, `mut` bindings, and clippy cleanliness.
- **Tests, comments, handoff, and owned paths:** All new tests in [m2s1_client.rs](../../../crates/atrium-client/tests/m2s1_client.rs#L436-L544), [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L727-L780), and [m2s1_bridge.rs](../../../app/src-tauri/tests/m2s1_bridge.rs#L466-L480) cover the intended cases, clean up child processes (`kill_on_drop` / `Old::drop` / explicit waits) and temp dirs, and have safe timing margins (`backoff` sum 50+100+200+400 = 750 ms; 20 ms vs 200 ms `EXIT_TIME`; 10 s `soon`/`LIMIT` timeouts). Note that [issue79-daemon-gone-in-check.md](../../../docs/agents/handoffs/issue79-daemon-gone-in-check.md#L86) already records that the `failed("gone")` mutation fails three `m2s1_client.rs` tests rather than the two estimated on line 61 because `replace_hello` forwards `Ended::Refused(Failed { message })` verbatim. All worker changes stay strictly within the brief's owned paths.
