# M1-65 review, round 2 (Neon)

## Verdict

**approve**

## Findings

None.

## Round 1 finding

**Fixed.** In commit `4902e1d6`, [perf.rs](../../../crates/atrium-daemon/examples/perf.rs#L343) replaces `while !socket.exists()` with `while UnixStream::connect(&socket).await.is_err()`, closing the race where the socket path exists after `bind` but before `listen` and causes the single `Wire::connect(&socket).await?` at [perf.rs](../../../crates/atrium-daemon/examples/perf.rs#L351) to fail with `ECONNREFUSED`.

- **Cannot hang past the 10-second deadline:** `tokio::net::UnixStream::connect` (`tokio` 1.54.1 / `mio` 1.2.4, imported at [perf.rs](../../../crates/atrium-daemon/examples/perf.rs#L29)) opens a non-blocking `AF_UNIX` `SOCK_STREAM` socket. On both macOS and Linux, `connect(2)` against a local Unix stream socket either fails immediately (`ENOENT`, `ECONNREFUSED`, `EACCES`, `EAGAIN`, etc.) or connects synchronously to the listening socket's accept queue and is immediately writable. Each failing iteration runs in microseconds, checks `waited.elapsed() > Duration::from_secs(10)`, and sleeps 10 ms, so the loop terminates at the existing 10-second deadline if the daemon never listens or exits early.
- **Does not distort harness measurements (RSS at start, idle CPU/RSS, ingest):**
  - The temporary `io::Result<UnixStream>` from `UnixStream::connect(&socket).await` is dropped at the end of the `while` condition, immediately closing the probe client before `Wire::connect(&socket)` runs.
  - On the daemon side ([server.rs](../../../crates/atrium-daemon/src/server.rs#L73), [server.rs](../../../crates/atrium-daemon/src/server.rs#L230)), the probe takes 1 of `MAX_CONNECTIONS` (32, [limits.rs](../../../crates/atrium-protocol/src/limits.rs#L56)), hits immediate EOF on `reader.read_u32().await?` in [codec.rs](../../../crates/atrium-daemon/src/codec.rs#L20) before any payload buffer or `Conn` is allocated, cancels `HELLO_TIMEOUT`, releases its semaphore permit, emits no logs, touches no store/hub state, and is reaped by `connections.join_next()` ([server.rs](../../../crates/atrium-daemon/src/server.rs#L99)).
  - Consequently, RSS at start ([perf.rs](../../../crates/atrium-daemon/examples/perf.rs#L352)), ingest and replay timings ([perf.rs](../../../crates/atrium-daemon/examples/perf.rs#L357)), and idle RSS/CPU ([perf.rs](../../../crates/atrium-daemon/examples/perf.rs#L409)) are unaffected.

## Checked and fine

- Commit `4902e1d6` touches only [perf.rs](../../../crates/atrium-daemon/examples/perf.rs#L344) (2 insertions, 1 deletion); no unused imports, borrow issues (`&socket` is borrowed and reused later), or lint violations are introduced.
- No remaining `socket.exists()`-only startup waits exist in `crates/atrium-daemon` tests or examples.
- The round 1 changes in `a85fc79e` are unchanged and intact across [m1_gate_r2_rules.rs](../../../crates/atrium-core/tests/m1_gate_r2_rules.rs#L1531), [common/mod.rs](../../../crates/atrium-daemon/tests/common/mod.rs#L55), [adversarial_recovery.rs](../../../crates/atrium-daemon/tests/adversarial_recovery.rs), [recovery.rs](../../../crates/atrium-daemon/tests/recovery.rs), and [protected_service_files.rs](../../../crates/atrium-daemon/tests/protected_service_files.rs).
- No product code was modified in `dev...HEAD`.
