# Contract m1 app holder review, round 2 (Neon)

## Verdict

**approve** — all three findings from round 1 are closed, and no new findings remain.

## Findings

None.

## Already on dev

- [server.rs](../../../crates/atrium-daemon/src/server.rs#L32) vs [connection.rs](../../../crates/atrium-client/src/connection.rs#L40): `APP_PLACE_WAIT` (`HELLO_TIMEOUT + 1s` = 6 s) exceeds `atrium-client`'s `IO_TIMEOUT` (5 s), so when all 32 slots are held by silent sockets timing out at 5 s, a waiting app can time out on `connect()` right before a slot frees and fall back to a retry.

## Checked and fine

- **Round 1 findings — all three closed:**
  1. *Finding 1 (closed descriptors 0, 1, and 2 in rule 4):* **closed.** [m1.md](../../../docs/contracts/m1.md#L84) now requires that on macOS, before anything else in `main` (and before any thread exists or any file is opened), each closed descriptor among 0, 1, and 2 becomes `/dev/null`, every inherited socket above 2 is closed, and any socket on 0, 1, or 2 stays because rule 1 inspects 0, 1, and 2. An honest app can no longer receive fd 0, 1, or 2 for its daemon socket, while launchers that pass sockets on stdout/stderr keep working.
  2. *Finding 2 (`without_place`, `atrium_host::peer` API, and `m2-stage1.md` alignment):* **closed.** [m1.md](../../../docs/contracts/m1.md#L86) separates the pre-`Hello` full-daemon wait (`verify_app_peer`, which grants only a place in line and no authority) from post-`Hello` authorization, fixes the `atrium_host::peer` API (`verify_app_peer` unchanged; `verify_app_connection(stream, expected) -> Result<VerifiedApp, PeerError>` for rule 1; `VerifiedApp::still_holds(&self, stream) -> Result<(), PeerError>` for rule 2; `VerifiedApp` holding `PeerInfo` with a private token; Linux adding nothing to `verify_app_peer`), and states that rule 1 applies whenever [m2-stage1.md](../../../docs/contracts/m2-stage1.md) acts on `Hello { replace }` from a verified App.
  3. *Finding 3 (rule 1 error/edge cases and unbuffered `Hello`):* **closed.** [m1.md](../../../docs/contracts/m1.md#L77) now specifies unbuffered `Hello` reading (no bytes past its frame pulled out of the socket), exact `MSG_PEEK | MSG_DONTWAIT` handling (`EAGAIN` required; bytes, EOF, and any other error fail), exact `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)` handling (daemon `unsi_conn_so == 0` fails; app descriptors returning `EBADF`, `ENOTSOCK`, or non-Unix `soi_kind` are not the connection; any other error fails), and exact second `LOCAL_PEERTOKEN` handling (any other token or any error fails).

- **macOS security closure across all orderings ([m1.md](../../../docs/contracts/m1.md#L76)):**
  - *Pipelined commands sent before `exec` (or exit + pid reuse):* `Hello` is read unbuffered ([codec.rs](../../../crates/atrium-daemon/src/codec.rs#L20)); once bullet 1's `LOCAL_PEERTOKEN` + Security checks accept the app, the stranger is already gone (`execve` terminates all other threads before changing image/`pidversion`), so any command it wrote before `exec` is already in the kernel socket buffer and rejected by bullet 2's `recv(..., MSG_PEEK | MSG_DONTWAIT)`. Half-closing (`shutdown(SHUT_WR)`) or closing returns `0` / error and also fails.
  - *Child-held connection while the stranger `exec`s the app (or exits and the app reuses its pid):*
    - If the child writes before bullet 2, `MSG_PEEK` sees bytes and fails.
    - If the child writes between bullet 2 and bullet 4, `so_last_pid` changes to the child and bullet 4's second `LOCAL_PEERTOKEN` comparison fails.
    - If the child holds the connection and writes after `Welcome`, `so_last_pid` changes to the child; rule 2's `still_holds` rejects any token mismatch or error (`ENOTCONN` if closed, `EINVAL` if exited, different `pid`/`pidversion` on reuse or `exec`) before acting on the message.
    - The app cannot be made to reset `so_last_pid` back to itself: descriptors 0, 1, and 2 are checked by `proc_pidfdinfo` (bracketed by bullet 4's full audit-token comparison against exit, `exec`, or pid reuse across the bare-pid lookup), inherited sockets above 2 are closed in `main` by rule 4 before any thread exists or file is opened (and `close()` does not update `so_last_pid`, measured in [S16-macos-identity.md](../../../docs/spikes/S16-macos-identity.md#L158) cases 7e and 7g), and hardened runtime strips `DYLD_PRINT_TO_FILE` / `DYLD_INSERT_LIBRARIES` before `main`.
  - *Named residuals:* `Welcome` reaching another process ([m1.md](../../../docs/contracts/m1.md#L90)), `Hello { replace }` stopping the daemon on rule 1 alone ([m1.md](../../../docs/contracts/m1.md#L90)), libraries injected into unhardened dev builds or on Linux ([m1.md](../../../docs/contracts/m1.md#L95)), and the Linux `exec` limit ([m1.md](../../../docs/contracts/m1.md#L91), [D-P014-app-holder-linux-limit.md](../../../docs/agents/decisions/D-P014-app-holder-linux-limit.md)).

- **Honest app compatibility ([connection.rs](../../../crates/atrium-client/src/connection.rs), [state.rs](../../../crates/atrium-client/src/state.rs), [lib.rs](../../../app/src-tauri/src/lib.rs)):**
  - `connect()` ([connection.rs](../../../crates/atrium-client/src/connection.rs#L261)) keeps `writer` local until `Welcome` is validated and only then passes a channel to `state.connected(...)`, so the app cannot send anything between `Hello` and `Welcome`.
  - All `DaemonCommand`s await their responses via `Client::command` / `bridge::run_command`, `RunEvent::Exit` calls `Client::shutdown()` without sending a trailing command ([lib.rs](../../../app/src-tauri/src/lib.rs#L1009)), and an `Unsubscribe` dropped on exit is redundant with connection close.
  - A waiting honest app against a full daemon (`without_place` in [server.rs](../../../crates/atrium-daemon/src/server.rs#L126)) passes `verify_app_peer` even with `Hello` already buffered, then passes `verify_app_connection` once `connection()` reads `Hello`.
  - `Hello { replace }` under PR 45's S16 step 7 sends nothing after `Hello`, keeps the socket open while reading `Incompatible` and checking `LOCAL_PEERTOKEN`, and composes cleanly with rule 1.
  - Every `ClientRole::App` test in [socket.rs](../../../crates/atrium-daemon/tests/socket.rs) and [adversarial_socket.rs](../../../crates/atrium-daemon/tests/adversarial_socket.rs) obeys rule 3.

- **Implementability without wire changes ([peer.rs](../../../crates/atrium-host/src/peer.rs), [server.rs](../../../crates/atrium-daemon/src/server.rs), [main.rs](../../../app/src-tauri/src/main.rs)):**
  - No wire message, frame format, or `PROTOCOL_VERSION` changes.
  - All `unsafe` stays inside `atrium-host` (`peer.rs` for rules 1–2; `process.rs` for rule 4 called at the top of [main.rs](../../../app/src-tauri/src/main.rs#L3)).
  - In [server.rs](../../../crates/atrium-daemon/src/server.rs#L228), `stream` is un-split through `grant` (for `verify_app_connection`), and after `stream.into_split()`, `OwnedReadHalf::as_ref()` supplies `&tokio::net::UnixStream` for `VerifiedApp::still_holds` before `handle()`. Every error case maps cleanly to existing `PeerError` variants and server responses (`Incompatible { message: "unverified client" }` in rule 1, close without acting in rule 2).

- **Consistency and evidence:**
  - Every rev 3.2 edit in [m1.md](../../../docs/contracts/m1.md#L7) is marked `(rev 3.2)` ([L76](../../../docs/contracts/m1.md#L76), [L91](../../../docs/contracts/m1.md#L91), [L95](../../../docs/contracts/m1.md#L95)).
  - Agrees with [m2-stage1.md](../../../docs/contracts/m2-stage1.md) (including PR 45's `origin/pedro/contract-s16-macos` branch: M2S1-19's `without_place` bounds, `Hello { replace }`, and `atriumd`'s rule 3) and with [D-P014-app-holder-linux-limit.md](../../../docs/agents/decisions/D-P014-app-holder-linux-limit.md).
  - All macOS and Linux claims match [S16-macos-identity.md](../../../docs/spikes/S16-macos-identity.md), [peer.rs](../../../crates/atrium-host/src/peer.rs), and [D-P014-app-holder-linux-limit.md](../../../docs/agents/decisions/D-P014-app-holder-linux-limit.md#L12) (which explicitly marks the `LD_PRELOAD` half as not run).
  - Clear and self-contained for implementation without guesswork.
