# Review: contract-s16-macos (PR #45, issue #43) — round 1

- **Reviewed commit:** `cd69c845` (`origin/dev..cd69c845`, branch `pedro/contract-s16-macos`)
- **Files changed:** `docs/contracts/m2-stage1.md`, `crates/atrium-host/src/peer.rs`
- **Verdict:** **rework** (2 major, 5 minor, 1 nit)

## Checks requested

1. **The 8 spike items (`docs/spikes/S16-macos-identity.md`, "Replacement text for the contract"):** all 8 are present in the right places in `docs/contracts/m2-stage1.md` with no change in meaning. Differences from the spike text:
   - Item 2 (step 7, lines 842–847): adds `"Like steps 1 to 6, step 7 applies once M2S1-18 merges."` at line 847. Sound and consistent with the interim rule.
   - Item 4 (line 837): also updates the trailing sentence from `"Demonstrated on macOS before M2S1-18 starts (§8)."` to `"Demonstrated on macOS 27.0.1: docs/spikes/S16-macos-identity.md, which also lists what stays open."` Accurate.
   - Item 6 (lines 849–852): adds `(M2S1-19; in before MACOS_DAEMON_CHECK becomes true)` to the heading, matching the spike's prose.
   - Item 7 (lines 874, 883–889): groups the three `atriumd` rows under `- M2S1-19, with the real atriumd:` with minor capitalization polish, updates the Test header to carve out M2S1-19, and adds a dedicated bullet at line 889 summarizing the spike's real-pid-reuse guidance (see Finding 4 for how that interacts with existing stubs).
   - Items 1, 3, 5, and 8 are verbatim.
2. **Author's unreviewed additions:** `"Like steps 1 to 6, step 7 applies once M2S1-18 merges."` is clean, and Appendix C (lines 1214–1222) accurately summarizes the change. Issues in M2S1-19's ownership row, dependencies, requirements, and the gate review plan are listed in Findings 1–6 and 8.
3. **Contradictions with the rest of the contract:**
   - **Interim rule** (lines 860–873): no contradiction. While `MACOS_DAEMON_CHECK` is `false`, `verify_daemon_peer` returns `Err(PeerError::Unsupported)`, so no `VerifiedDaemon` is constructed and `before_hello`/`after_reply` are never called.
   - **"Replacing an older daemon" vs rule 2**: contradiction / underspecified shutdown interaction — **Finding 1**.
   - **S17** (lines 895–909): no contradiction. `MACOS_DAEMON_CHECK` stays a single-line constant, `M2S1-18` waits for `M2S1-19`, and `own_install()`'s `proc_pidpath` path matches `SecCodeCopyPath` in the macOS bundle layout.
   - **Connection limits**: regression risk for N11 app priority when full and ambiguous bounds — **Finding 2**.
   - **`docs/contracts/m1.md` §4**: no contradiction. Sending `Incompatible` and half-closing the write side still delivers EOF right after `Incompatible`, fixes roles at `Hello`, and processes no further frames on that connection. (`verify_app_peer` itself is tracked separately in #44.)
4. **Single-owner check:** `crates/atrium-daemon/src/main.rs`, `crates/atrium-daemon/tests/m2s1_step7.rs`, and the new rule-3 function + tests in `crates/atrium-host/src/process.rs` each have one owner (M2S1-19; no other M2S1 task or open PR owns them). `crates/atrium-host/src/peer.rs` remains cleanly partitioned by section (declarations: contract; new bodies: M2S1-09, with macOS arms including `before_hello`/`after_reply` transferring to M2S1-18; M1's `verify_app_peer`: #44). `crates/atrium-daemon/src/server.rs` has a missing handover from #44 in §2 — **Finding 3**.
5. **`crates/atrium-host/src/peer.rs` vs §3.5:** `#[cfg(target_os = "macos")] pub enum BeforeHello { Ready, Closed }` and `#[cfg(target_os = "macos")] impl VerifiedDaemon { before_hello, after_reply }` match §3.5 in signature, `cfg`, visibility, and `unimplemented!("M2S1-18")` stubs. Two doc/type-list mismatches: **Findings 7 and 8**.

## Findings

1. **[Major] `docs/contracts/m2-stage1.md:851,855,1173` — `Replacing an older daemon` conflicts with rule 2 and M2S1-19 requirement 2 on shutdown**
   - **Why:** On protocol ≥ 3 `Hello { replace: Some(mode) }`, `atriumd` must both send `Incompatible` under rule 2 (half-close and keep the socket open until the app closes it, so `after_reply()` does not get `ENOTCONN`) and stop itself (`request_stop`). Two conflicting readings exist across M2S1-19, M2S1-07b, and M2S1-09/18:
     - If M2S1-19 aborts rule 2's wait immediately on `Phase::Stopping` to satisfy `"never delays the daemon's stop beyond what M1 allows"` (line 1173), and M2S1-07b stops the daemon upon `replace`, the daemon closes the socket before the app finishes `after_reply()`, breaking `replace` on macOS.
     - Conversely, line 855 says `"The app waits for the lock to be released"` without saying the app closes the `Incompatible` connection first. If the app keeps that socket open while waiting for the lock, `atriumd` stalls for rule 2's full timeout (or M1's `FINISH_PATIENCE`, 2 s) before finishing shutdown.
   - **Fix:** State in "Replacing an older daemon" (line 855) that after verifying `Incompatible` (including step 7 on macOS), the app closes that connection before waiting for the lock; and clarify in line 855 and M2S1-19 requirement 2 (line 1173) that on stop, an already-sent `Incompatible` still waits for the client's close within M1's existing `FINISH_PATIENCE` (so stopping does not cut off `after_reply()`), while a connection still waiting for `Hello` ends immediately on stop.

2. **[Major] `docs/contracts/m2-stage1.md:850,886,1173` — Full-daemon `Hello` wait risks regressing N11 app priority and leaves bounds/timeouts imprecise**
   - **Why:** In `crates/atrium-daemon/src/server.rs`, when all `MAX_CONNECTIONS` places are taken, `without_place` uses one shared `refusals` semaphore (`MAX_REFUSALS`, 8) for both (a) verified app connections waiting in line for the first freed place (gate review N11: silent sockets cannot lock the app out) and (b) excess non-app connections being refused. Before rule 1, non-app connections in `without_place` wrote `Incompatible` and exited almost immediately without waiting for client input. With rule 1 (wait for `Hello` before refusing, also when full) and rule 2 (wait for client close after `Incompatible`), `MAX_CONNECTIONS + MAX_REFUSALS` silent non-app sockets can hold all `refusals` permits for `HELLO_TIMEOUT` (5 s) at a time and cause `serve()` to drop the real app immediately. In addition, M2S1-19 requirement 2 says `"keeps its place until it ends"`, which conflates `MAX_CONNECTIONS` slots with `MAX_REFUSALS` permits, and does not state the wait limit for a full-daemon client that never sends `Hello` (`HELLO_TIMEOUT`, then silent close) or the overflow behaviour when the refusal bound itself is full (immediate silent close, compatible with rule 1 and `BeforeHello::Closed`).
   - **Fix:** Rewrite M2S1-19 requirement 2 (line 1173) to distinguish seated connections (`MAX_CONNECTIONS`) from full-daemon connections (bounded by the refusal pool, waiting at most `HELLO_TIMEOUT` for `Hello` before closing silently, and closed immediately with no bytes sent past the bound), and require that non-app connections waiting in the refusal pool cannot starve a verified app waiting for a freed place (e.g., keeping a separate or reserved wait bound for the app).

3. **[Minor] `docs/contracts/m2-stage1.md:83,1036,1040` — `server.rs` ownership omits handover from #44, and M2S1-19's `Depends on` cites `#43` while leaving `#44` unnamed**
   - **Why:** Open issue #44 owns `crates/atrium-daemon/src/server.rs` before M2S1-19 (#46) and M2S1-07b (#8), but §2 line 83 assigns `server.rs` to M2S1-19 (`"until it merges, then M2S1-07b's"`) without stating that it transfers from #44 when #44 merges. In §8 line 1036, `Depends on` lists `#43` (which this very PR closes, making it stale on merge) while leaving `#44` unnamed as `"the open fix to verify_app_peer in server.rs"`. Line 1040 also states only `"M2S1-19 goes before 07b"`.
   - **Fix:** In §2 line 83, write `crates/atrium-daemon/src/server.rs` (**from #44 when it merges**, then M2S1-07b's). In §8 line 1036, drop `#43` and name `#44` (`#44 (verify_app_peer in server.rs)`). In §8 line 1040 (and optionally Appendix C line 1219), note the `#44 → M2S1-19 → 07b` order for `server.rs`.

4. **[Minor] `docs/contracts/m2-stage1.md:889,1010` — Ignored real-pid-reuse tests conflict with the un-ignored stubs rule and two existing stubs in `m2s1_daemon_peer.rs`**
   - **Why:** Line 889 puts the macOS rows that need a real reused pid into `#[ignore]`d tests in `m2s1_daemon_peer_hostile_macos.rs`, started by hand. However, §8 line 1010 requires every task's DoD to include `"its un-ignored m2s1_* stubs"`, and `crates/atrium-host/tests/m2s1_daemon_peer.rs` (lines 55–69) already has two `#[ignore = "M2S1-18"]` stubs explicitly described for pid reuse (`s16_peer_exiting_before_inspection_is_refused` and `s16_macos_pid_reuse_between_security_lookup_and_region_is_refused`). It is left unstated how M2S1-18 reconciles those two CI stubs with line 889 and line 1010.
   - **Fix:** State in line 889 (and/or M2S1-18 requirement 2 at line 1169) that the `#[ignore]`d real-pid-reuse tests in `m2s1_daemon_peer_hostile_macos.rs` are an explicit exception to §8's un-ignored-stubs rule, and that the corresponding CI stubs in `m2s1_daemon_peer.rs` test the fast deterministic exit/`exec` cases on macOS.

5. **[Minor] `docs/contracts/m2-stage1.md:888,1147,1169,1172` — Ambiguous hostile-test ownership for M2S1-19's macOS Test row**
   - **Why:** Line 874 carves M2S1-19's rows out of M2S1-18, including one macOS-only row (line 888: inherited sockets on fds 2 and 20 and closed fds 0 and 1). However, M2S1-13b (line 1147) skips all `"S16's macOS rows"` (`"M2S1-18 writes their hostile versions"`), and M2S1-18 requirement 2 (line 1169) still says `"pass the Test's macOS rows on a Mac, and write their hostile versions"`, even though M2S1-18 does not own `crates/atrium-daemon/tests/m2s1_step7.rs` or rule 3. That leaves unclear who owns the hostile version of M2S1-19's macOS row (such as `/dev/fd/20` read/write/poll against `atriumd`).
   - **Fix:** Narrow line 1169 to `"pass its Test's macOS rows on a Mac"` (matching line 874), and state explicitly in lines 1147 and 1172 that M2S1-19 owns the hostile version of its macOS row in `crates/atrium-daemon/tests/m2s1_step7.rs`.

6. **[Minor] `docs/contracts/m2-stage1.md:1183` — Gate review plan overstates the six steps and leaves a stale conditional sentence**
   - **Why:** Line 1183 says `"The six steps work as written but left a gap, so S16 gained step 7. If a step isn't available as written, S16 is amended (with Astra's review) before M2S1-18 starts;"`. The spike's own Verdict table (`docs/spikes/S16-macos-identity.md` lines 7 and 17) states that **five** of the six steps work as written and step 1 needed a change, and the trailing `"If a step isn't available as written..."` is pre-spike future tense now that #43 is the amendment.
   - **Fix:** Replace those two sentences with `"Done: docs/spikes/S16-macos-identity.md — five of the six steps work as written, step 1 needed a clarification, and S16 gained step 7 plus atriumd's three rules (amended in #43, reviewed by Astra before M2S1-18 starts);"`

7. **[Minor] `crates/atrium-host/src/peer.rs:198-199` — `own_install()` doc comment equates `proc_pidpath` with a canonical path**
   - **Why:** Lines 198–199 read `"This app's own install, from its executable's canonical path. On macOS that is what proc_pidpath gives for the app's own pid, read once at start (S16)."` Calling `proc_pidpath`'s output `"its executable's canonical path"` blurs the exact distinction in S16 (line 823) and spike case 1i: on macOS it is the kernel's `proc_pidpath` spelling, not `realpath`/`std::fs::canonicalize`, and it is kept for the process's lifetime.
   - **Fix:** Reword lines 198–199 to: `"This app's own install. On Linux, from its executable's canonical path; on macOS, from the path proc_pidpath gives for the app's own pid, read once at start and kept (not realpath; S16)."`

8. **[Nit] `docs/contracts/m2-stage1.md:102` — `BeforeHello` omitted from §3's runtime-types list**
   - **Why:** Line 102 lists `DaemonInstall` and `VerifiedDaemon` as non-serde, non-specta runtime types, and `BeforeHello` is a new public runtime enum in §3.5 (`crates/atrium-host/src/peer.rs:158`) right beside them.
   - **Fix:** Add `BeforeHello` after `VerifiedDaemon` on line 102.

## What I ran

- `cargo fmt --all --check` — passed
- `cargo clippy -p atrium-host --all-targets -- -D warnings` — passed (macOS)
- `cargo test -p atrium-host --lib` — passed (21 passed, 0 failed, macOS)

## What I could not check

- Linux compilation and clippy (`#[cfg(target_os = "macos")]` gating on non-macOS targets)
- Full workspace build/tests (`cargo check --workspace`)
- GitHub Actions CI on PR #45 (`checks (macos)` and `checks (linux)` were both still `in_progress` at review time)
