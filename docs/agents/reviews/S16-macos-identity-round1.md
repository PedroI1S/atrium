# S16-macos-identity review (round 1)

Reviewer: Gemini 4 Neon, read-only
Commit reviewed: 239841392a0e248000191d45970ed69ab11cb1e8 (compared with origin/dev 4525311dc103f8555451466950995b428254d98a)
Verdict: rework

Findings:

1. [Major] Proposed Step 7 can still be bypassed on Welcome (via inherited stderr + sosend) and deterministically on Incompatible, contradicting the report's security claims
- Files & lines: docs/spikes/S16-macos-identity.md:28,32,46-47
- Why it is wrong:
  (a) Welcome bypass: A same-user stranger S accepts conn_fd, forks child C (which keeps conn_fd), duplicates conn_fd onto fd 2 (stderr) with O_NONBLOCK, closes its own conn_fd, and execs the real, unmodified atriumd (even with Hardened Runtime and Developer ID notarization) with ATRIUM_HOME pointed at an attacker temp folder so its lock does not collide. Steps 1–6 pass against S (real atriumd), and nothing_waiting() passes. After the app sends Hello, C reads Hello and writes a forged Welcome (daemon_pid: S.pid) padded with legal JSON whitespace (widening read_control + serde_json::from_slice to milliseconds) followed by a valid frame filling the socket buffer. Before the app calls LOCAL_PEERTOKEN, C connects to S's decoy socket with an unverified Hello { role: App }, triggering S's eprintln! (crates/atrium-daemon/src/server.rs:247) on fd 2 (conn_fd). In XNU (bsd/kern/uipc_usrreq.c:824, bsd/kern/uipc_socket.c:2097), soo_write -> sosend calls so_update_last_owner_locked(so, current_proc()) BEFORE sosendcheck (uipc_socket.c:2142) returns EAGAIN on a full non-blocking socket — resetting peerso->last_pid back to S.pid while writing 0 stray bytes (and eprintln! runs inside a spawned connection task, so S stays alive). Step 7 then reads S's exact Step 1 token, accepts C's forged Welcome, and leaves C in clean control of the session. This refutes line 46 ("It proves who sent the first reply, not every later message. A later sender would need a copy of the connection from the real atriumd.") and line 32 ("sending makes the sender the socket's last user").
  (b) Incompatible bypass & understated impact: In 6e or 7a, C deterministically passes Step 7 with zero race by reading Hello, writing a forged Incompatible (daemon_pid: S.pid), and closing conn_fd so LOCAL_PEERTOKEN returns ENOTCONN. Line 47 claims the worst result is that the real daemon is asked to stop via replace. In fact, under docs/contracts/m2-stage1.md:834 and crates/atrium-client/src/connection.rs:304-316, a forged Incompatible with protocol_version: 2 never sends replace — it blocks the app and displays attacker-controlled message, daemon_version, and running_turns asking the user to quit the daemon (DoS + UI spoofing), and protocol_version >= 3 also displays those attacker-controlled fields before replace.
- Fix:
  (a) Correct lines 32 and 46 to state that LOCAL_PEERTOKEN reflects any socket syscall (sosend/soreceive/sopoll/etc.) by the pinned process, not only sending Welcome, and either propose hardening atriumd against inherited socket fds (closing/reopening stdio or refusing socket fds on startup) or note the residual limit / propose a daemon-side handshake proof.
  (b) Correct line 47 to state the full DoS and UI-spoofing impact of a forged Incompatible (including protocol_version: 2), and consider proposing that atriumd's refuse() (crates/atrium-daemon/src/server.rs:165-173) hold the socket open briefly after shutdown(SHUT_WR) waiting for client EOF (up to REFUSAL_PATIENCE) so protocol >= 3 Incompatible does not require accepting ENOTCONN.

2. [Major] Proposed Step 7 refuses an honest atriumd when busy (without_place) or when closing cleanly before Hello (POLLHUP/EOF)
- Files & lines: docs/spikes/S16-macos-identity.md:28; spikes/s16-macos-identity/src/checker.rs:227-239
- Why it is wrong:
  (a) In crates/atrium-daemon/src/server.rs:129-143, when all connection slots are full and without_place falls through, an honest atriumd immediately calls refuse(inner, stream, "too many clients"), writing an Incompatible frame and closing BEFORE the client sends Hello. Proposed Step 7 ("After step 6 and before Hello is sent, nothing may be waiting to be read on the socket") refuses this honest daemon as unverified.
  (b) checker.rs:227-239 uses poll(POLLIN, 0) and reports any return of 1 as "the peer sent something before Hello". On macOS, a clean peer close/EOF (e.g., daemon stopping or dropping a connection at server.rs:90) also makes poll return 1 (POLLHUP/POLLIN with 0 readable bytes), misclassifying a normal Ended::Unreachable (connection.rs:281-283) as a hard daemon-verification refusal.
- Fix:
  - In docs/spikes/S16-macos-identity.md:28, distinguish clean peer close/EOF before Hello (treat as disconnected/unreachable, not an identity failure) from readable bytes waiting before Hello, and reconcile without_place in server.rs:129-143 (either require server.rs to wait for Hello or close silently when out of slots, or specify how pre-Hello Incompatible is handled).
  - In spikes/s16-macos-identity/src/checker.rs:227-239, check readable bytes (e.g., recv with MSG_PEEK | MSG_DONTWAIT or FIONREAD) so EOF/POLLHUP is not reported as pre-Hello data.

3. [Minor] Proposed contract text is incomplete/misplaced for own_install(), Step 7's API seam and M2S1-18 scope, and the Test pid-reuse row
- Files & lines: docs/spikes/S16-macos-identity.md:26-41
- Why it is wrong:
  (a) Line 40 says "`own_install()` takes the app's own path from `F_GETPATH` on its opened executable..." without scoping it to macOS (F_GETPATH does not exist on Linux, while m2-stage1.md:811 is shared across OSes), and does not specify what path is opened (std::env::current_exe() / _NSGetExecutablePath) or what happens if the binary was replaced/unlinked after launch (where reopening by path can fail or open the new file, unlike proc_pidpath(getpid())).
  (b) Lines 26-28 place Step 7 inside verify_daemon_peer's pre-handshake list (m2-stage1.md:817-823, before line 830 "Then the handshake"), omit the VerifiedDaemon API seam needed so atrium-client/src/connection.rs can run the pre-Hello and post-handshake checks against the private DaemonPin (m2-stage1.md:329-335), omit updating M2S1-18 at m2-stage1.md:1138 ("steps 1–6" -> "steps 1–7"), and line 28's second sentence names only Welcome before mentioning Incompatible in the third sentence.
  (c) Line 36 adds a real pid-reuse case to S16's Test for M2S1-18 without stating how it runs under CI (a real wraparound took 95 s in the report and 183 s / 198,169 starts in this review run, which risks timing out or flaking macOS CI unless marked hostile/manual or given a test seam).
- Fix:
  - Scope line 40 to macOS and state how the executable/path is obtained (e.g. F_GETPATH on current_exe() opened at startup, or proc_pidpath(getpid())).
  - Specify the contract edits to m2-stage1.md:329-335, 830, and 1138 (VerifiedDaemon method for Step 7 across the handshake, "After Welcome or Incompatible is read whole", and M2S1-18 updated to steps 1–7).
  - Clarify in line 36 whether the pid-reuse row is a hostile/manual test or how it stays fast/deterministic in CI.

4. [Minor] Minor spike test, safety, and source-citation gaps
- Files & lines:
  - spikes/s16-macos-identity/src/bin/cases/main.rs:80-83: Case 1a with Step 7 only calls reply_is_from_pinned() and skips nothing_waiting(), unlike 1b (main.rs:101), while docs/spikes/S16-macos-identity.md:107 groups "1a and 1b with step 7". Fix: call check.nothing_waiting() before peer.ask("write Welcome") in 1a.
  - spikes/s16-macos-identity/src/bin/cases/main.rs:826-840,916-929: In 6e, e.peer and its orphan child both run atriumd (e.program) rather than a stranger binary (e.other). Fix: start e.peer with e.other (stranger) and reuse its pid with e.program (atriumd), or state in the report that 6e's orphan ran atriumd.
  - spikes/s16-macos-identity/src/bin/peer.rs:156-171: map() passes libc::MAP_FIXED for any non-zero hint; if the hypothesis under test were false (something mapped below main), MAP_FIXED would silently overwrite existing memory and cause UB. Fix: pass hint without MAP_FIXED (or check the range is unmapped first) and check whether the returned address is < main.
  - spikes/s16-macos-identity/src/mac.rs:391-397: region_at() checks `if got <= 0` and reads io::Error::last_os_error(); if proc_pidinfo ever returned 0 without setting errno, a stale EINVAL would silently return Ok(None). Fix: only inspect last_os_error() when got < 0, and return an explicit error for got == 0.
  - docs/spikes/S16-macos-identity.md:137: The C snippet writes `uint64_t reserved[2];` instead of Apple's actual field names `uint64_t p_reserve2; uint64_t p_reserve3;` in xnu-12377.121.6 bsd/sys/proc_info_private.h:51-52 (and uint32_t p_reserve2; uint64_t p_reserve3; uint64_t p_reserve4; in xnu-10002.61.3:49-51). Fix: use the exact field names from XNU (matching mac.rs:27-28).

What I ran and checked:
- `./spikes/s16-macos-identity/run.sh`: exit 0 — 43 cases, 40 facts, 3 gaps (6e, 7a, 7b), 0 unexpected; 5 of 5 pids reused genuinely in 198,169 starts / 183 s (macOS 27.0.1 26A434, Apple M4 arm64, xnu-13432.1.9, Rust 1.99.1). Verified no leftover /tmp/s16-* folders and no leftover processes.
- `cargo fmt --check` (in spikes/s16-macos-identity): pass.
- `cargo clippy --all-targets --locked -- -D warnings` (in spikes/s16-macos-identity): pass.
- Checked all Apple XNU references against apple-oss-distributions/xnu tags xnu-10002.61.3 and xnu-12377.121.6: proc_info_private.h (lines 44/134 and 45/55/150), uipc_usrreq.c (lines 876 and 902), and mach_loader.c (lines 2234 and 2569 + x86_64 soft-pagezero block at 2608–2636) all match (except the field-name shorthand noted in Finding 4).
- Checked local macOS SDK headers (sys/proc_info.h, libproc.h, bsm/libbsm.h, Security/SecCode.h): all FFI structs/sizes/prototypes match, and PROC_PIDUNIQIDENTIFIERINFO is absent from the SDK as reported.
- Checked owned paths (only spikes/s16-macos-identity/**, docs/spikes/S16-macos-identity.md, docs/agents/briefs/S16-macos-identity.md, docs/agents/handoffs/S16-macos-identity.md), single dependency (libc = "0.2"), no signal by pid, no home paths or machine identifiers in any committed file (only owner name Pedro / PedroI1S/atrium#7 in the brief header).

What I could not check:
- macOS 14.2 or any macOS version other than 27.0.1, Intel Macs / Intel spike builds, foreign-owned files (needs root), Developer ID / notarized signatures, or the real atriumd/app binaries.
- Kernel source for macOS 27 (xnu-13432.1.9) is not published.
- Did not build or test the root workspace, per instructions.
