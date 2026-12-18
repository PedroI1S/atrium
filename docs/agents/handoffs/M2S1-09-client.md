# M2S1-09-client · issue #10

## Status

Implemented requirements 1–5 in the assigned paths. The Linux task suites pass. One existing host lifecycle assertion fails in the sandbox. macOS and live daemon verification remain outstanding. No contract edits or commits in this run.

## Implementation and coverage

- Requirements 1–4 and §3.4. `app/src-tauri/tests/m2s1_bridge.rs` checks two-window routing, input and detach authority, immediate revocation on window close, survival through queue overflow and recovery, raw Tauri channel bytes, command registration and workspace fan-out. The existing capability covers main and view-* windows. Application commands are registered in the handler list.
- §3.4, S10 and S14. `crates/atrium-client/tests/m2s1_client.rs` checks binary framing, read-only check output, size limits, dropped-input notices, one terminal close on lag, sibling progress, reconnect with reused wire ID, late opens and workspace snapshot, sync, updates and late-window replay. `connection.rs` tests four ready controls per ready input frame. The client has no outbound event lane. The bridge bounds new commands at 10 seconds. Existing M1 session and export deadlines are unchanged.
- S11 and §3.4. `app/src/daemon/client.test.ts` checks OSC 52, OSC 8 file and JavaScript links and a 1 MiB title as opaque bytes, fixed command names and raw input with the attachment token. `reduce.test.ts` covers reset, removal, sync and bounded history. Terminal emulation and link handling belong to the terminal UI task.
- Requirement 5 and S16. `crates/atrium-host/tests/m2s1_daemon_peer.rs` exercises real copied children, dev and stable layouts, wrong roots and names, unsafe modes, replacement including an old hard link, exit before inspection and ESRCH on the retained pidfd. Numeric reuse is modeled by substituting another live child's PID after exit. The kernel was not forced to recycle a PID. The unprivileged run exercised the foreign-owner predicate in `peer.rs`. The real chown branch requires root.
- S16. The bridge supplies host verification through the client's callback to preserve the dependency graph. Linux checks the connected process and held lock before Hello and again before publishing a normal handshake. `m2s1_client.rs` rejects fabricated Welcome and Incompatible PIDs and refuses unchecked App connections. `m2s1_bridge.rs` exercises verified App traffic, wrong and changing lock identities, fresh peer refusal before replacement Hello, lock release, both protocol 2 stop modes through the original pidfd, stable protocol 2 refusal, failure text and the active-check flag. The Linux scripted daemon runs M1 app verification. `upgrade.rs` tests lock refusal and the Unsupported exception.

## Verification on Linux

Rust 1.99.1, offline, with `CARGO_TARGET_DIR=target` and `CARGO_BUILD_JOBS=8`. Counts exclude nested invocations of fixture children.

| Suite | Passed | Failed | Ignored or todo |
| --- | ---: | ---: | ---: |
| atrium-app | 90 | 0 | 0 |
| atrium-client | 51 | 0 | 0 |
| atrium-host | 88 | 1 | 8 |
| Rust total | 229 | 1 | 8 |
| pnpm test | 398 | 0 | 42 |

- Compiled with `cargo test --no-run`. The final three-crate run used `env CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=8 cargo test --offline -p atrium-host -p atrium-client -p atrium-app --no-fail-fast`. The eight ignored host tests belong to M2S1-04. No M2S1-09 stubs remain ignored.
- The only failure was `secure_dir_creates_0700_and_refuses_symlink_0755_and_other_owner` at `crates/atrium-host/tests/lifecycle.rs:115`. The host refused /usr correctly. Its owner appears as UID 65534 in this namespace, while the assertion requires the text “owned by uid 0”. This file is outside the brief. Recheck on a Linux runner where /usr reports UID 0.
- Five consecutive passes of all three focused suites, 35 entries per run including two fixture entry points. The breakdown was 16 bridge, 9 client and 10 daemon peer. The two frontend daemon test files passed 21 tests. Full Vitest ran 23 passing files with 5 skipped.
- Passed `cargo fmt --all -- --check`, `cargo clippy --offline -p atrium-host -p atrium-client -p atrium-app --all-targets -- -D warnings`, `git diff --check origin/dev`, and `pnpm typecheck` in app.
- Temporary defects made the Linux tests fail on unsafe modes and owners, bad layout, substituted identity, ignored ESRCH, fabricated greeting PIDs, ignored lock mismatches, wrong refusal text, skipped fresh verification and lock wait, wrong stop signal, cross-window input, lost resync attachment, JSON output, missing handler, lost workspace sync or replay, wrong dropped-byte count, reused tokens and input starvation. All mutations were removed. New red tests also reproduced the extra Detached after Lagged, input after detach, oversized workspace delivery, a mid-handshake lock change, a hard-linked rebuild and unbounded webview history.
- Reviewed the diff for races, waits and ineffective assertions. Copy through exec is serialized within each test binary after reproducing ETXTBSY. Fixture waits and lock release are bounded. Idle streams end on close, window teardown or disconnect. No worker processes left running.

## Pending verification

- Before M2S1-18, run the same three-crate command on a Mac. No Apple target was available here. The four interim rows are `s16_interim_macos_check_is_unsupported`, `s16_interim_macos_connects_without_a_check`, `s16_interim_macos_replaces_protocol_3_without_a_check` and `s16_interim_macos_sends_nothing_to_protocol_2`. Also check `only_unsupported_on_interim_macos_skips_verification` and `s16_bridge_reports_whether_the_check_is_active`. Only Unsupported in dev skips verification. The protocol 3+ row uses incompatible version 4. Protocol 2 must show PID, path and a quit request without sending a signal. MACOS_DAEMON_CHECK remains false. Full macOS identity checks belong to M2S1-18.
- After M2S1-07b, repeat against the live daemon with verified App and refused peers. Cover workspace subscription and reconnect, terminal and check streams across windows, resync, input overflow and closure, replay under a control flood, and fresh replacement restricted to verified App connections. This run used scripted peers and Tauri channels without a live desktop webview.
