# M1-65 review, round 1 (Neon)

## Verdict

**request changes**

## Findings

1. **Major — [crates/atrium-daemon/tests/m1_65_app_peer_holder.rs:274-281](../../../crates/atrium-daemon/tests/m1_65_app_peer_holder.rs#L274): `a_stranger_that_becomes_the_app_gets_nothing_for_its_child` can pass without exercising rule 2 (`still_holds`).**
   - **Concrete case:** This is the only daemon-level test for rule 2 (`VerifiedApp::still_holds` in [crates/atrium-daemon/src/server.rs:294-299](../../../crates/atrium-daemon/src/server.rs#L294)), where the stranger's child gets past `Hello` and is cut off on its first command. Because the assertion checks only `!answer.contains("\"request_id\":77")`, the test still passes if `verify_app_connection` wrongly refuses `"child"` at `Hello` with `Incompatible`, if `wait_for_bytes` times out (`first no answer`), or if the child exits early before printing `command …`—none of which reach `still_holds`.
   - **Fix:** Assert that `first` is `Welcome` and that the connection was then closed after the child sent command 77, e.g. `first.contains("\"welcome\"") && answer.starts_with("command closed") && !answer.contains("\"request_id\":77")`.

2. **Minor — [crates/atrium-daemon/tests/m1_65_app_peer_holder.rs:91-141](../../../crates/atrium-daemon/tests/m1_65_app_peer_holder.rs#L91), [254-264](../../../crates/atrium-daemon/tests/m1_65_app_peer_holder.rs#L254): `Stranger::drop` kills only `APP` and can leave the forked grandchild helper behind.**
   - **Concrete case:** `the_stranger_gets` spawns `stranger` in the test runner's process group. `STRANGER` calls `fork()`, leaving a grandchild that polls `FIONREAD` for up to 15 s and blocks in `read_exact`, while the parent `exec`s `APP`. `Stranger::drop` calls only `self.child.kill()` and `self.child.wait()` on `APP`. If `assert_eq!(stranger.line(), "app runs")` fails or `line_later().await` times out, the grandchild is orphaned and keeps running; even on a passing run, `APP` is killed without waiting for the grandchild to exit.
   - **Fix:** Spawn `stranger` in its own process group (`CommandExt::process_group(0)` or `atrium_host::supervise::spawn_group`), and in `Stranger::drop` kill that process group before `self.child.wait()` (while the leader is unreaped so its pid/pgid cannot be reused) and wait until the group drains (`rustix::process::test_kill_process_group` returns `ESRCH`).

3. **Minor — [crates/atrium-host/src/peer.rs:3-5](../../../crates/atrium-host/src/peer.rs#L3): module doc comment still says the check runs only once at `Hello`.**
   - **Concrete case:** Lines 3–5 state `"The check is done once per connection, at Hello, and pins the process (audit token on macOS, pidfd on Linux) so pid reuse can't swap it."` After M1-65, on macOS `verify_app_connection` checks rule 1 at `Hello` and `VerifiedApp::still_holds` re-checks `LOCAL_PEERTOKEN` on every later message (contract §4, rev 3.2), directly contradicting the module header.
   - **Fix:** Update lines 3–5 to explain that on macOS `Hello` verifies both peer identity and that the app holds the connection (`verify_app_connection`) and each subsequent message re-checks the audit token (`VerifiedApp::still_holds`), while Linux keeps the single connect-time `SO_PEERPIDFD` check (D-P014).

## Already on dev

None found in the inspected paths.

## Checked and fine

- **macOS rules and event ordering ([crates/atrium-host/src/peer.rs](../../../crates/atrium-host/src/peer.rs), [crates/atrium-daemon/src/server.rs](../../../crates/atrium-daemon/src/server.rs), [crates/atrium-daemon/src/codec.rs](../../../crates/atrium-daemon/src/codec.rs)):**
  - `codec::read_client` reads exact frame bytes (`u32`, `u8`, `read_exact`) directly from the unbuffered `UnixStream` / `OwnedReadHalf`, so no bytes past `Hello` are consumed before `verify_app_connection`.
  - `verify_app_connection` checks uid first (`peer_cred` and `token_euid`), runs `verify_peer` and keeps the exact `AuditToken` used by `SecCodeCopyGuestWithAttributes`, then runs `before_welcome` in contract order: `recv(MSG_PEEK | MSG_DONTWAIT)` (requiring `EAGAIN` / `WouldBlock`; bytes, `0`, and all other errors fail), `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)` on daemon's own fd (`unsi_conn_so == 0` fails) and app's fds `0..=2` (`EBADF`, `ENOTSOCK`, and `soi_kind != SOCKINFO_UN` ignored; all other errors and unexpected lengths fail closed), and finally `same_user` (`LOCAL_PEERTOKEN` bit-for-bit equal to the pinned token).
  - In `connection`, `grant` uses `verify_app_connection` before `Welcome` (any error returns `Incompatible { message: "unverified client" }` and closes, with no role downgrade). In the read loop, `app.still_holds(reader.as_ref())` runs after each frame is read whole and before `serde_json::from_slice` or `handle`; any error breaks and closes the connection. `hub.add_conn` sends nothing unsolicited before a client message.
- **`unsafe` code ([crates/atrium-host/src/peer.rs:314-334](../../../crates/atrium-host/src/peer.rs#L314), [483-564](../../../crates/atrium-host/src/peer.rs#L483)):**
  - `SocketFdInfo` is `#[repr(C)]`, 8-byte aligned, plain integers only (zeroing is valid), with compile-time assertions matching `<sys/proc_info.h>` (`size_of == 792`, `soi_so == 160`, `soi_kind == 256`, `unsi_conn_so == 264`), and `PROC_PIDFDSOCKETINFO == 3`, `SOCKINFO_UN == 3`.
  - `unix_socket` converts `pid` via `try_from`, clears thread-local `errno` (`*libc::__error() = 0`) before `proc_pidfdinfo`, treats `got <= 0` with `errno == 0` as an error (fails closed), and rejects any `got != size`.
  - `before_welcome`'s `libc::recv` uses a live fd and a 1-byte `&raw mut byte` buffer with `MSG_PEEK | MSG_DONTWAIT`. Every `// SAFETY:` comment accurately justifies its block.
- **Honest app and full daemon ([crates/atrium-client/src/connection.rs](../../../crates/atrium-client/src/connection.rs), [app/src-tauri/src/bridge.rs](../../../app/src-tauri/src/bridge.rs), [app/src-tauri/src/lib.rs](../../../app/src-tauri/src/lib.rs), [crates/atrium-daemon/src/server.rs:133-155](../../../crates/atrium-daemon/src/server.rs#L133)):**
  - `atrium-client` sends `Hello`, awaits `Welcome` before sending any subscriptions or commands, and keeps the connection open until `Client::shutdown` on app exit.
  - `without_place` still checks `is_the_app` via `verify_app_peer` before `Hello` is read, then hands off to `connection`, which enforces `verify_app_connection` and `still_holds`. Covered by [crates/atrium-daemon/tests/socket.rs](../../../crates/atrium-daemon/tests/socket.rs).
- **Linux build and behaviour:**
  - Inspected all `#[cfg(target_os = …)]` paths in `peer.rs`, `server.rs`, [crates/atrium-host/tests/m1_65_app_connection.rs](../../../crates/atrium-host/tests/m1_65_app_connection.rs), and [crates/atrium-daemon/tests/m1_65_app_peer_holder.rs](../../../crates/atrium-daemon/tests/m1_65_app_peer_holder.rs). `VerifiedApp`, `_pin`, `still_holds`, Linux `platform::verify_peer`, and test imports/helpers compile cleanly without unused items under `-D warnings`, and Linux behaviour stays unchanged per D-P014.
- **Other tests, brief, and handoff:**
  - `what_a_stranger_sent_before_it_became_the_app_is_not_obeyed`, `a_connection_that_is_the_apps_standard_error_is_refused`, `on_linux_the_stranger_is_still_taken_for_the_app`, and all three tests in [crates/atrium-host/tests/m1_65_app_connection.rs](../../../crates/atrium-host/tests/m1_65_app_connection.rs) test what they claim deterministically (single-threaded runtime synchronization, `FIONREAD` constants accurate on macOS and Linux).
  - Scope stays within the brief's owned paths (S16 items untouched), and the handoff ([docs/agents/handoffs/M1-65-app-peer-holder.md](../../../docs/agents/handoffs/M1-65-app-peer-holder.md)) accurately describes the changes and open items.
