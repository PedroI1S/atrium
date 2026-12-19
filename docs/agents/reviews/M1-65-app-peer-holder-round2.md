# M1-65 review, round 2 (Neon)

## Verdict

**approve**

## Findings

None. All three findings from [M1-65-app-peer-holder-round1.md](../../../docs/agents/reviews/M1-65-app-peer-holder-round1.md) are **closed**:

1. **Round 1 #1 (Major — child test didn't require rule 2):** **closed.** [a_stranger_that_becomes_the_app_gets_nothing_for_its_child](../../../crates/atrium-daemon/tests/m1_65_app_peer_holder.rs#L289) now asserts `first.contains("\"welcome\"") && answer.starts_with("command closed")`, so the test fails if `verify_app_connection` rejects `"child"` at `Hello`, if `wait_for_bytes` times out, if the child exits before reporting `command …`, or if rule 2 (`still_holds`) is removed and command 77 is answered.
2. **Round 1 #2 (Minor — `Stranger::drop` could orphan the forked grandchild):** **closed.** [the_stranger_gets](../../../crates/atrium-daemon/tests/m1_65_app_peer_holder.rs#L271) spawns `stranger` in its own process group (`.process_group(0)`), and [Stranger::drop](../../../crates/atrium-daemon/tests/m1_65_app_peer_holder.rs#L142) sends `Signal::KILL` to that process group via `Pid::from_child(&self.child)` while the leader is still unreaped, reaps the leader with `self.child.wait()`, and waits until `test_kill_process_group(group)` stops returning `Ok(())` (bounded by `common::SOON`). Because `stranger` is dropped before `folder` on both normal return and unwind, both `APP` and the forked grandchild are terminated and drained without signalling any other process.
3. **Round 1 #3 (Minor — stale `peer.rs` module doc comment):** **closed.** [peer.rs](../../../crates/atrium-host/src/peer.rs#L1) now accurately documents [`verify_app_connection`] (peer verification + holding check at `Hello`), [`VerifiedApp::still_holds`] (re-check for each later message on macOS), and the Linux stated limit (D-P014).

## Already on dev

None found in the inspected paths.

## Checked and fine

- **macOS rules and event ordering ([peer.rs](../../../crates/atrium-host/src/peer.rs#L97), [peer.rs](../../../crates/atrium-host/src/peer.rs#L483), [server.rs](../../../crates/atrium-daemon/src/server.rs#L208), [codec.rs](../../../crates/atrium-daemon/src/codec.rs#L19)):**
  - `codec::read_client` reads exact frame bytes directly from the unbuffered `UnixStream` / `OwnedReadHalf`, leaving any trailing bytes in the kernel receive buffer for `before_welcome`.
  - `verify_app_connection` checks uid first (`peer_cred` and `token_euid`), validates the exact `AuditToken` through `SecCodeCopyGuestWithAttributes` + `SecCodeCheckValidity` (keeping it in `Pin`), and runs `before_welcome` in contract §4 rev 3.2 order: `recv(MSG_PEEK | MSG_DONTWAIT)` requiring `WouldBlock` (`EAGAIN`), `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)` on the daemon's own fd (`unsi_conn_so == 0` fails) and the app's fds `0..=2` (`EBADF`, `ENOTSOCK`, and non-Unix `soi_kind` ignored; all other errors and unexpected lengths fail closed), and finally `same_user` (`LOCAL_PEERTOKEN` bit-for-bit equal to the pinned token).
  - In `connection`, `grant` uses `verify_app_connection` before `Welcome` (any error returns `Incompatible { message: "unverified client" }` and closes, with no downgrade). In the post-`Welcome` read loop, `app.still_holds(reader.as_ref())` runs after each frame is read whole and before `serde_json::from_slice` or `handle`, breaking and closing on any error. `hub.add_conn` sends nothing unsolicited.
- **`unsafe` code ([peer.rs](../../../crates/atrium-host/src/peer.rs#L277), [peer.rs](../../../crates/atrium-host/src/peer.rs#L483)):**
  - `SocketFdInfo` is `#[repr(C)]`, plain integers with no padding (zeroing is valid), and compile-time assertions verify the `<sys/proc_info.h>` layout (`size_of == 792`, `soi_so == 160`, `soi_kind == 256`, `unsi_conn_so == 264`, `PROC_PIDFDSOCKETINFO == 3`, `SOCKINFO_UN == 3`).
  - `unix_socket` converts `pid` via `try_from`, zeroes thread-local `errno` (`*libc::__error() = 0`) before `proc_pidfdinfo`, fails closed on `got <= 0` with `errno == 0` or any error other than `EBADF`/`ENOTSOCK`, and rejects any `got != size`.
  - `before_welcome`'s `libc::recv` uses a live fd and valid 1-byte buffer with `MSG_PEEK | MSG_DONTWAIT`. Every `// SAFETY:` comment accurately justifies its block.
- **Honest app and full daemon ([connection.rs](../../../crates/atrium-client/src/connection.rs#L223), [bridge.rs](../../../app/src-tauri/src/bridge.rs#L321), [lib.rs](../../../app/src-tauri/src/lib.rs#L1019), [server.rs](../../../crates/atrium-daemon/src/server.rs#L127), [socket.rs](../../../crates/atrium-daemon/tests/socket.rs#L244), [adversarial_socket.rs](../../../crates/atrium-daemon/tests/adversarial_socket.rs#L60)):**
  - All `ClientRole::App` callers send `Hello`, wait for `Welcome`, and keep the connection open until their commands finish or app exit.
  - `without_place` still identifies the app before `Hello` via `verify_app_peer` and then hands off to `connection`, which enforces `verify_app_connection` and `still_holds`.
- **Linux build and behaviour ([peer.rs](../../../crates/atrium-host/src/peer.rs#L102), [peer.rs](../../../crates/atrium-host/src/peer.rs#L1020), [server.rs](../../../crates/atrium-daemon/src/server.rs), [m1_65_app_connection.rs](../../../crates/atrium-host/tests/m1_65_app_connection.rs), [m1_65_app_peer_holder.rs](../../../crates/atrium-daemon/tests/m1_65_app_peer_holder.rs)):**
  - Every `#[cfg(target_os = …)]` branch, `VerifiedApp`, `_pin`, `still_holds`, and all test imports/helpers compile cleanly without unused items under `-D warnings`, and Linux behaviour remains unchanged per [D-P014](../../../docs/agents/decisions/D-P014-app-holder-linux-limit.md).
- **Tests, brief, and handoff ([m1_65_app_peer_holder.rs](../../../crates/atrium-daemon/tests/m1_65_app_peer_holder.rs), [m1_65_app_connection.rs](../../../crates/atrium-host/tests/m1_65_app_connection.rs), [brief](../../../docs/agents/briefs/M1-65-app-peer-holder.md), [handoff](../../../docs/agents/handoffs/M1-65-app-peer-holder.md)):**
  - All daemon and host tests are deterministic, verify their stated cases on both macOS and Linux, and stay within the brief's owned paths (S16 items untouched). The handoff matches the implementation and accurately states the open items (rule 4).
