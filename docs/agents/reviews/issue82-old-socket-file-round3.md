# issue82-old-socket-file review, round 3 (Neon)

## Verdict

**approve** — No findings in the diff since round 2 (`6da1de40..HEAD`).

## Findings

None.

## Already on dev

- [server.rs](../../../crates/atrium-daemon/src/server.rs#L126-L143): `without_place` does not notice peer EOF while awaiting `slots.acquire_owned()` for up to `APP_PLACE_WAIT` (6 s) — tracked separately; this change never probes a pre-existing daemon.
- [lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L464) and [lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L504): `std::thread::sleep(POLL_INTERVAL)` sleeps a full 10 ms regardless of remaining time before `deadline`.

## Checked and fine

- **Consistency with `listens` and harmlessness ([lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L360-L388)):** `listens` reads `socket_file(socket)` before `listener(socket)` spawns its scoped thread and tokio runtime (~50–200 µs). A poll that stats during macOS `bind` caches the initial `ctime` while the subsequent `connect` succeeds after `listen()`, so the next poll sees the updated `ctime` and probes once more; `server::bind`'s `chmod` ([server.rs](../../../crates/atrium-daemon/src/server.rs#L46-L49)) can add at most one further state. That yields at most 2–3 probes total against a daemon that is just starting (never full, never every 10 ms). Re-reading `socket_file` after `listener` would risk caching the new daemon's own socket if it bound in the meantime, so keeping the pre-probe read is right.
- **Strict pre-existing check ([lifecycle.rs](../../../crates/atrium-host/tests/lifecycle.rs#L664-L671)):** `before` finishes `bind` before `Start::new` reads `socket_file(ready)`, and `before` stays bound and unremoved until after `assert!(before.accept().is_err(), ...)`, so keeping `"the one from before was asked"` strict cannot flake. Likewise in `atriumd`, `server::serve` drops its listener ([server.rs](../../../crates/atrium-daemon/src/server.rs#L99)) before `InstanceLock::drop` unlinks the socket ([lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs#L17)).
- **Relaxed threshold and loop in host tests ([lifecycle.rs](../../../crates/atrium-host/tests/lifecycle.rs#L505-L509), [lifecycle.rs](../../../crates/atrium-host/tests/lifecycle.rs#L675-L721)):**
  - Right code on Linux and macOS (including slow/busy CI) produces at most 2 questions per bound test socket (`<= FEW = 3`), waits on events bounded by `PATIENCE` (60 s), uses `WATCHED` (200 ms) only to assert no excess polling, and cleans up both `scripted_daemon` and `TempDir` on exit or panic.
  - Both defects still fail reliably: removing `*other = file;` produces ~18–20 questions in `WATCHED` (well above `FEW = 3`) in both tests; leaving `Listener::Unnamed` uncached fails `another_daemon_that_closes_at_once_is_not_asked_at_every_poll` on macOS because the tight `accept()` + `yield_now()` loop now runs for the full `WATCHED` window instead of sleeping after the first accept (preventing a second connection from waiting in the backlog and getting named).
  - Portable standard Unix Rust (Rust 2024, `rust-version = "1.99"`), no clippy or unused-code issues.
- **Comments, handoff, and owned paths ([issue82-old-socket-file.md](../../../docs/agents/handoffs/issue82-old-socket-file.md)):** Every comment, test name, failure message, count (`FEW = 3`, `5` rounds, `200 ms`), and mutation entry matches the code. Worker commits since `6da1de40` (`da6d10c8`, `10ace8b5`) touch only owned paths ([lifecycle.rs](../../../crates/atrium-host/src/lifecycle.rs), [lifecycle.rs](../../../crates/atrium-host/tests/lifecycle.rs), and [issue82-old-socket-file.md](../../../docs/agents/handoffs/issue82-old-socket-file.md)).
