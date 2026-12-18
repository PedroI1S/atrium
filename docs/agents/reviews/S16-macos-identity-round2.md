# S16-macos-identity review (round 2)

- **Verdict:** rework
- **Commit reviewed:** `469847dce79817531fd3665355d2dd36f005e6cd` (rework diff `23984139..469847dc`, branch `agent/opus/S16-macos-identity`, issue #7)
- **Reviewer:** Gemini 4 Neon `high`, read-only

## Round 1 findings status

All four findings from round 1 are closed:
1. **Round 1 #1 (Major — Step 7 `Welcome` stderr bypass and `Incompatible` `ENOTCONN` bypass):** Closed. Cases 7c and 7d reproduce the stderr/full-socket bypasses honestly; Step 7 now rejects inherited descriptors 0–2 via `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)` before `Hello`, rejects `ENOTCONN` after `Incompatible` as well (9d, 9e), requires half-close after `Incompatible` (9c), accurately describes `LOCAL_PEERTOKEN` as naming the last socket user rather than sender, and states the protocol-2 DoS and UI-spoofing impact.
2. **Round 1 #2 (Major — Step 7 refuses honest daemon on busy refusal or clean close before `Hello`):** Closed. `mac::waiting` uses `recv(MSG_PEEK | MSG_DONTWAIT)` to separate clean close (`0` / `ECONNRESET` -> unreachable, 9a) from waiting bytes (9b), and Rule 1 requires `atriumd` to send nothing before reading `Hello`.
3. **Round 1 #3 (Minor — incomplete contract text):** Closed. `own_install()` is macOS-only via `proc_pidpath` on the app's own pid (backed by the new `own_path` facts), the `VerifiedDaemon` API (`before_hello`, `after_reply`, `BeforeHello`) and handshake placement after line 830 are specified, M2S1-18 is updated to "steps 1–7", and real pid reuse is moved out of CI to an ignored manual hostile test.
4. **Round 1 #4 (Minor — five spike/citation gaps):** Closed. Case 1a runs full `before_hello()` + `reply_is_from_pinned()`, 6e starts the first peer as a stranger (`bystander`), `map()` verifies `mac::is_unmapped` before `MAP_FIXED` and offsets each page, `written()` clears `errno` and rejects a `0` return explicitly, and the C struct uses Apple's exact `p_reserve*` field names.

## Findings

1. **[Major] `docs/spikes/S16-macos-identity.md:11,35,72-78,95` and `docs/agents/handoffs/S16-macos-identity.md:29-30` — Internal contradiction on whether the third `atriumd` rule is required or recommended, and gap 7f is understated.**
   - **Why:**
     - **Contradiction:** Under "Replacement text for the contract" item 6 (`docs/spikes/S16-macos-identity.md:72-76`), all three `atriumd` rules—including closing every inherited socket first in `main`—are grouped together as rules "which step 7 needs" and that "must be in before `MACOS_DAEMON_CHECK` becomes `true`". In contrast, the Verdict (`line 11`, "two small rules"), Step 7 recommendation (`line 35`, "as a second, small change"), "What stays open" (`line 95`), and the handoff (`docs/agents/handoffs/S16-macos-identity.md:29-30`, "Two rules for `atriumd` (needed by step 7)" vs "A third rule for `atriumd` (recommended)") treat the third rule as optional/recommended.
     - **Understated 7f (`docs/spikes/S16-macos-identity.md:95`):** Line 95 describes 7f only as "`atriumd` is led to **write** to a file that is really `/dev/fd/20`". By the report's own XNU evidence (`line 222` and `token_timing`), **any** socket syscall on `/dev/fd/N`—a **read** (`soreceive`), a **poll**, or a **write** (`sosend`), including a non-blocking call that fails with `EAGAIN` and transfers 0 bytes—updates `peerso->last_pid` via `so_update_last_owner_locked`. Because an attacker who `exec`s `atriumd` controls its entire `argv` and environment, triggering a read-only open+read on `/dev/fd/N` (for example via an environment-driven path read by libc or a dependency such as `TZ=/dev/fd/20`, or any path `atriumd` reads) is much easier than triggering an arbitrary-path write and adds no stray bytes to the connection.
     - **Rule 3 should be required:** `atriumd` is already being changed for Rules 1 and 2 before `MACOS_DAEMON_CHECK` turns on, and Rule 3 is a small macOS-only startup step. Making Rule 3 required (rather than merely recommended) closes 7f across reads, polls, and writes, and also prevents an honest `atriumd` started with closed standard streams (0–2) from receiving an `accept()`ed client socket on fd 0, 1, or 2 and failing Step 7's descriptor check. (The app-side 0–2 check still remains required to defend against pre-`main` output such as `OBJC_HELP=1` and any unhardened daemon.)
   - **Fix:** Make Rule 3 consistently **required** before `MACOS_DAEMON_CHECK` becomes `true` across `docs/spikes/S16-macos-identity.md:11,35,72-78,95` and `docs/agents/handoffs/S16-macos-identity.md:29-30,47` (stating that Rule 3 replaces socket or closed descriptors 0–2 with `/dev/null` and closes all other inherited sockets). Update `docs/spikes/S16-macos-identity.md:95` to describe 7f accurately as any **read, poll, or write** on `/dev/fd/N` (and note it applies only to an `atriumd` without Rule 3).

2. **[Minor] `docs/spikes/S16-macos-identity.md:49-51,58-64,66,80-87` — Small omissions in the copy-ready contract text.**
   - **Why:**
     - **Pre-Hello ordering (`lines 49-50`):** The two pre-Hello bullets say "*Right before `Hello` is sent*" and "*Also before `Hello`*" without specifying that the `MSG_PEEK` check must run **before** the `proc_pidfdinfo` check (as `checker.rs:267-270` does). If implemented in the reverse order on a peer that sent a forged reply and closed (9b / 7b+close), `unsi_conn_so == 0` would report `BeforeHello::Closed` (unreachable) instead of refusing the peer.
     - **Missing Test rows for the `atriumd` rules (`lines 80-86`):** Item 6 adds three required `atriumd` rules to the contract, while item 7 only lists M2S1-18's app-side Test rows and omits Test rows verifying the `atriumd` rules themselves (no bytes sent before `Hello` including when full, half-close + brief hold after `Incompatible`, and inherited sockets dropped first in `main`).
     - **Missing line references and `#[cfg]` alignment (`lines 58-64,66,80,87`):** Items 1, 2, 3, and 5 give exact `docs/contracts/m2-stage1.md` line numbers (all verified exact: 818, 830, 329–335, 1138), whereas items 4, 7, and 8 omit their target lines (`827`, `852–860`, and `337` / `811–813`). Also, in item 3 (`line 63`), `pub enum BeforeHello` is un-gated while `impl VerifiedDaemon` (`line 58`) is `#[cfg(target_os = "macos")]`; gating `BeforeHello` under `#[cfg(target_os = "macos")]` too (or stating explicitly that it is cross-platform) removes ambiguity when copying into §3.5.
   - **Fix:** State in item 2 (`lines 49-50`) that `MSG_PEEK` runs before the `proc_pidfdinfo` check; add the Test rows for the three `atriumd` rules in item 7 (owned with the `atriumd` change); add the missing line references to items 4 (`line 827`), 7 (`lines 852–860`), and 8 (`lines 337, 811–813`); and clarify `#[cfg(target_os = "macos")]` on `BeforeHello` in item 3.

3. **[Minor] `spikes/s16-macos-identity/src/bin/peer.rs:85-105` and `spikes/s16-macos-identity/src/mac.rs:538-563` — Two edge cases in the spike's `drop_inherited_sockets` / `own_sockets` prototype.**
   - **Why:**
     - In `peer.rs:85-105`, `drop_inherited_sockets()` opens `/dev/null` into a local `File` `null` and `dup2`s it onto any socket fd `<= 2`. If a caller launched the process with fd 0, 1, or 2 closed, `File::open("/dev/null")` receives that low fd (which is a vnode, not a socket), and dropping `null` at function return closes that standard fd again.
     - In `mac.rs:540-555`, `own_sockets()` uses a fixed 4096-entry buffer and returns an error if `count == 4096`. On macOS a caller can raise `RLIMIT_NOFILE` past 4096 before `exec`; querying the required buffer size first via `proc_pidinfo(pid, PROC_PIDLISTFDS, 0, NULL, 0)` avoids a hard cap.
   - **Fix:** Query `PROC_PIDLISTFDS` with a null buffer first to size the allocation in `mac.rs:538-563`, and in `peer.rs:85-105` ensure `null` is kept on an fd `> 2` (or `dup2`'d onto closed standard streams too and only closed when `null.as_raw_fd() > 2`) so the prototype is safe to reuse in `atriumd`.

## Assessment of Step 7 security and source citations

- **Does Step 7 hold against every case it claims to close?** Yes (with `MSG_PEEK` ordered before `proc_pidfdinfo`, per Finding 2). I found no bypass for 6e, 7a–7e, 7g, 9e, or pre-`main` stderr output (`OBJC_HELP=1`):
  - The no-bracket argument (`docs/spikes/S16-macos-identity.md:68`) is sound: because `pidversion` changes permanently on exit, pid reuse, or `exec`, an equal token in `after_reply()` proves the Step 1 process generation stayed alive continuously through `before_hello()` and `after_reply()`, so `not_a_standard_stream()` inspected that exact generation.
  - `soi_so` and `unsi_conn_so` match XNU `bsd/kern/socket_info.c` (verified against `xnu-10002.61.3` lines 74 and 180 via `VM_KERNEL_ADDRPERM`, and `xnu-12377.121.6` lines 76 and 182 via `VM_KERNEL_ADDRHASH`) and macOS 27.0.1 SDK `<sys/proc_info.h>` (`sizeof(struct socket_fdinfo) == 792`, offsets `soi_so = 160`, `soi_kind = 256`, `unsi_conn_so = 264`, `PROC_PIDFDSOCKETINFO = 3`, `SOCKINFO_UN = 3`, `PROX_FDTYPE_SOCKET = 2`). Checking `ours.connected_to == 0` first prevents a `0 == 0` false match.
  - XNU `bsd/kern/uipc_socket.c` `so_update_last_owner_locked` lines (`2097` in `xnu-12377.121.6`, `2234` in `xnu-10002.61.3`) are exact.
  - The only remaining Step 7 bypass without `atriumd` hardening is 7f (non-standard inherited descriptor `>= 3` touched via `/dev/fd/N`), which Rule 3 closes once required (Finding 1).
- **Contract line references:** Lines `818` (item 1), `830` (item 2), `329–335` (item 3), and `1138` (item 5) match `docs/contracts/m2-stage1.md` verbatim. Items 4, 7, and 8 need explicit line references (`827`, `852–860`, and `337` / `811–813`, Finding 2).
- **Safety and hygiene:** Only owned paths changed; single dependency (`libc`); no signal by pid; no temp folders or spike processes left behind after the run; no personal paths or machine identifiers in any committed file.

## What was run

- `cargo fmt --manifest-path spikes/s16-macos-identity/Cargo.toml --check`: pass.
- `cargo clippy --manifest-path spikes/s16-macos-identity/Cargo.toml --all-targets --locked -- -D warnings`: pass.
- `./spikes/s16-macos-identity/run.sh`: exit 0 — 58 cases and 57 facts, 8 gaps (6e, 7a–7e by the six steps / token alone, and 7f by step 7), 0 unexpected; 5 of 5 real pid reuses in 99,105 starts / 91 s (macOS 27.0.1 26A434, Apple M4 arm64, xnu-13432.1.9, Rust 1.99.1). Verified `git status --short` is clean and no `/tmp/s16-*` folders remain.
- Verified XNU source lines in `apple-oss-distributions/xnu` tags `xnu-10002.61.3` and `xnu-12377.121.6` (`bsd/kern/socket_info.c`, `bsd/kern/uipc_socket.c`) and local macOS SDK `<sys/proc_info.h>`.

## What could not be checked

- macOS 14.2 or any macOS version other than 27.0.1, Intel Macs / Intel builds of the spike, foreign-owned files (needs root), Developer ID / notarized signatures, or the real `atriumd` / app binaries.
- Kernel source for macOS 27 (`xnu-13432.1.9`) is not published.
- Did not build or test the root workspace.
