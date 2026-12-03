# M1 gate review — Astra section (architecture, scope, overall verdict)

Reviewer: Claude Opus 5.5 standing in for GPT-6 Astra (D-198). Read-only review of the snapshot `c65f6d9a` in `/Users/pedro/atrium-wt/M1-51-gate-review`. Its code is identical to `d3864400` (checked with `git diff --stat d3864400 c65f6d9a -- crates app scripts`, which shows only PLAN.md and docs). Saved by the orchestrator from the reviewer's final message, 2026-12-02. The orchestrator confirmed finding 1.1's code (`crates/atrium-daemon/src/lib.rs:698-701`).

## Verdict

**Pass with conditions.** The M1 architecture is in place and follows the contract:
- `atriumd` owns sessions, the store and policy. The app is a thin client over a versioned, length-prefixed protocol (version 2) with a TypeScript drift check. The schema has not changed since the freeze.
- Both adapters are now registered in the shipped binary. This was the M1-20 blocker, fixed by M1-22 and covered by `tests/binary_adapters.rs`.
- Every UI gap from M1-20 (rename, export, end, archive, rules editor, Security disclosures, enforcement details, batch approvals, ⌘⇧J) is present and runs in the 27-check demo on both platforms.
- Every public type or wire change since the freeze has a change request or decision behind it.

What keeps this from a clean pass:
1. **Security escalation (1.1):** Atrium's login-service files and app executable are missing from the protected set. That breaks D-050 and contract §9, and can let a same-user agent replace what starts as `atriumd`.
2. **No recorded live run** with the real Claude Code and Codex through `atriumd` and the app. D-072 still owes this.
3. **Linux §14 rows rest on evidence from before M1-23/M1-24/rev4.** Linux time-to-interactive (TTI) was never measured under D-111's conditions, and macOS has no pop-out measurement.
4. **The release App identity (contract §4) is not implemented, and no decision defers it.**

None of these needs an architectural change. Items 1 and 4 are small code or decision changes; items 2 and 3 are runs. Under D-120 every finding below goes back as rework, or gets a recorded exception, before `main` moves.

## Findings

### Security escalations (for Neon to confirm; I did not audit the evaluator in depth)

**1.1 [major, security: lets a same-user process act as the user's Atrium] Service units and the app executable aren't protected from writes.**
- **Where:**
  - `crates/atrium-daemon/src/lib.rs:698-700` builds `protected_paths` from only `runtime_dir`, `data_dir` and `current_exe()`, which is the daemon binary.
  - `crates/atrium-host/src/lifecycle.rs:678-680` and `:848-875` install `~/Library/LaunchAgents/dev.atrium.daemon.plist` and `~/.config/systemd/user/atriumd.service`, plus the wants link systemd creates when the unit is enabled. Neither path is protected.
  - The app executable isn't protected either. It is the sibling of `atriumd`, found by `daemon_executable()` in `app/src-tauri/src/bridge.rs`.
- **What was promised:** D-050 ("its config, service units and app binary can't be written"), contract m1.md §9, and the `atrium-self` hard-deny text at `crates/atrium-protocol/src/policy.rs:457-458` ("...writing its config, socket and service files or its app").
- **Concrete case:** a Home thread asks to write `~/Library/LaunchAgents/dev.atrium.daemon.plist`, or to edit `~/.config/systemd/user/atriumd.service`.
  - Normal preset: an ordinary Home write, so Ask. It can be approved and remembered as an "Always" rule.
  - FullAccess: Allow. FullAccess is reachable over the wire (`sessions.rs:344-346`, `commands.rs:122-126`, tested by `tests/sessions.rs:1693`).
  - The next login then starts an arbitrary program as "atriumd". That program owns the socket, and the app doesn't authenticate the daemon.
  - The same applies to overwriting the app binary.
- **Tests:** none. The core and daemon tests never mention `LaunchAgents` or `atriumd.service`.
- **Fix:**
  - Add the plist path, the systemd unit, its `default.target.wants` link and the app executable (the whole `.app` bundle on macOS) to `protected_paths` when the daemon starts, using the same `resolved()` helper.
  - Add core tests (Write, Edit and `mv`/`cp`/`ln` shell targets come back HardDeny under every preset, FullAccess included) and one daemon test through the session gate.
- **Run for the orchestrator after the fix:** `cargo test -p atrium-core --test adversarial_m1_18` and `cargo test -p atrium-daemon --test sessions`, plus the new test names.

No other escalations from my section. I saw nothing that reaches Allow on a credential or deletes outside a workspace.

### Contract conformance

**2.1 [major] Release daemons refuse the app: the App identity isn't compiled in, and no decision defers that.**
- **Where:**
  - `crates/atrium-daemon/src/main.rs` (about lines 115-122): `app_identity = if cfg!(debug_assertions) { File(..) } else { AppIdentitySource::None }`.
  - `crates/atrium-daemon/src/server.rs:154`: `None => Err("no app identity is known")`.
- **Against:** contract §4, where the designated requirement is "compiled into release daemons".
- **Result:** a `--release` build of app and daemon can't connect as App. Daily use today works only on debug or perf builds, which trust the identity file.
- **False comment:** `app/src-tauri/src/bridge.rs:311` says "A release daemon has the identity compiled in and ignores the file."
- **Fix (either):**
  - (a) Implement `AppIdentitySource::Fixed` from a build-time designated requirement or cdhash, with a test that a release-configured server accepts the matching identity and rejects others.
  - (b) Have the driver record a decision moving this to M8 packaging, and correct the comment.

**2.2 [minor] `unsafe` outside the allowed crates.**
- **Rule:** contract §2 limits `unsafe` to `atrium-host`; D-061 adds `app/src-tauri/src/macos.rs`.
- **Breaches:**
  - `crates/atrium-daemon/src/main.rs:76` (`#[allow(unsafe_code)] fn extend_provider_path`) and `:101` (`unsafe { std::env::set_var("PATH", ..) }`). Added in `aae8363a` (M1-22).
  - Test-only `#[allow(unsafe_code)]` in `app/src-tauri/src/upgrade.rs:115,136` (M1-35).
- **Fix:**
  - Don't change the process environment. Compute the merged PATH once and pass it explicitly to adapter spawns: `Command::env`, which the supervisor already uses. The daemon can also call before any thread starts through an `atrium-host` helper.
  - Move the upgrade tests' environment changes behind an `atrium-host` test helper, or record a D-061 amendment.

**2.3 [minor] The fake provider is stored as Claude.**
- **Where:** `crates/atrium-daemon/src/fake.rs:37` (`PROVIDER: Provider = Provider::Claude`).
- **Result:** synthetic threads export as "Claude Code" (`crates/atrium-core/src/history/export.rs:968-970`) and count as Claude in the provider column.
- **Status:** recorded as a follow-up in session 2026-12-02-1, `## Next` item 4, with no D-120 exception.
- **Fix:** a test-only `Provider::Fake`, or an `is_synthetic` flag that export labels, plus a test.

**2.4 [minor] An expired Claude login shows only "provider error".**
- **Status:** recorded in the same session log, no exception.
- **Rule:** contract §11 / PLAN M1 promise a clear failure state for a missing or expired login.
- **Fix:** map the Claude auth-failure result to the existing typed `NotLoggedIn` error the app already renders for a missing login, and add a fixture test.

**2.5 [nit] PLAN §3.3 disagrees with the contract.** PLAN says the Codex Home `approval_policy=on-request`. The contract, D-050 and `crates/atrium-agents/src/codex/adapter.rs:174-176` use `untrusted`. Fix: correct PLAN §3.3.

### Scope: live end-to-end evidence

**3.1 [major] No record of a live Home chat with the real Claude Code and Codex through `atriumd` and the app.**
- **What exists:**
  - Every demo check (`app/src/m1-demo.ts`, 27/27 on macOS and Linux, D-188) uses the fake agent.
  - Claude is covered only by recorded fixtures (last recorded 2026-11-12, `TESTED_VERSIONS = ["2.1.308"]` at `claude/adapter.rs:99`).
  - Codex live checks were adapter-level with the recorder (M1-08L, D-189). They found six defects, which M1-47 fixed, but they were not re-run through the app.
- **Owed:** D-072 lists what M1-07 owed with a real provider: approvals and questions end to end, "Always…" from a live request, the daemon's stale refusal, Resume, real markdown and usage, a probed agent in Settings. It was never discharged. `docs/demos/M1-demo.md` has a live section with no record that it was run.
- **Fix:** run the live section of `docs/demos/M1-demo.md` on `c65f6d9a`, on macOS and Linux, with both providers, and record it in a review file. Cover:
  - an approval, an "Always" rule and a denial;
  - a Claude question answered and one declined;
  - stop, then resume;
  - `kill -9 atriumd` mid-turn, then reconnect;
  - export;
  - Settings probe output.

  Re-record Claude fixtures if the installed version is newer than 2.1.308.

**3.2 [minor] Codex live items X1/X3 are still open with no decision.**
- **What's open:** whether `approvalPolicy:"untrusted"` survives across versions (the `-c` key is rejected in 0.167.2), native `fileChange` denial, `grantRoot` decline, and granular options.
- **Contradiction:** `docs/agents/m1-must-fix.md` X1 says both "patch approval live-verified" and "file-change approval isn't live-verified".
- **Already safe:** the handshake check at `codex/adapter.rs:189` (`verify_effective_policy`) fails closed, so security holds.
- **Fix:** cover these in the 3.1 run, or record a decision moving them to M2 with that fail-closed reasoning.

**3.3 [minor] The GUI scripts were last run Nov 12-15, before M1-23, M1-24, P4 and M1-48.**
- **Scripts:** `live_check.py`, `chat_check.py`, `screenshots.py`.
- **What they cover:** contract §11 forced close, crash and draft recovery.
- **Fix:** re-run `python3 app/scripts/live_check.py` and `chat_check.py` on the snapshot on both platforms.

**3.4 [minor] The Linux tray has never been verified.** GNOME has no tray; rodrigo is now on KDE. Fix: one KDE run checking the tray icon, the unread badge and the menu actions. Otherwise record a decision.

### Performance (§14)

**4.1 [major] The Linux §14 rows have no evidence on final code.**
- **What exists:** only M1-14a (2026-11-13) and M1-14b (2026-11-15), both before M1-23, M1-24 batching, P4 and rev4.
  - Idle: 151.4-152.5 MiB private PSS, about 158.7-160 MB against D-111's 165 MB.
  - Streaming p99: 21-22 ms, before batching.
  - Pop-out: 71.2 MiB.
- **TTI:** never measured under D-111's conditions (from `main`, load below 2.5, preload in place). Those runs were 377/391 ms at load 2 without preload, and 345/362 ms at load 3.3-4.4 with preload.
- **macOS pop-out:** no measurement, and no committed command exists for it (`startup_bench.py:394,449` run pop-out only on Linux).
- **Not reported anywhere:** the "reported, not gated" rows (keystroke-to-paint p95, first launch after reboot), on either platform.
- **Fix, on Linux at `c65f6d9a`:**
  - `python3 app/scripts/startup_bench.py`, with load below 2.5 checked by hand
  - `python3 app/scripts/stream_bench.py --runs 3`
  - `cargo run --profile perf -p atrium-daemon --example perf`
  - add a macOS pop-out mode to `startup_bench.py` and run it
  - record keystroke-to-paint and cold-start numbers, or have the driver record that they are dropped
  - commit the raw JSON, or its hashes, next to the report

**4.2 [minor] The bench scripts don't implement §14 as amended.**
- `app/scripts/stream_bench.py:113-114` applies the literal `overGateFramePct <= 1.0 and p99 <= 33` on both platforms. D-196's text says that reading applies only on Linux, and the code applies the amended reading on neither.
- The same script raises a TypeError when p99 is `None`, before it can print INVALID (noted in D-196, not fixed).
- `app/scripts/startup_bench.py`:
  - `:18` still says "Linux is a goal (D-041)", but D-111 makes it a gate.
  - `:60` uses `GATE_MB = 150` on both platforms; Linux is 165 MB under D-111.
  - `:430-433` reports Linux TTI as a goal.
  - It prints load but doesn't refuse to run above 2.5.
- **Fix:** gate values per platform following D-111 and D-196, a None guard, a load check, and fixed comments.

**4.3 [nit] Units are ambiguous in the reports.** `docs/spikes/M1-macos-checks.md` mixes MiB and MB. The worst idle sample was 149.6 MiB (about 156.9 MB) in one 2-second spike, under 5 s, so it isn't a gate failure. Fix: state the unit per row.

### Process

**5.1 [minor] `docs/agents/m1-must-fix.md` is stale.**
- S5, S7, S8, S11, K6, K8, K10 and R1-R3 still show 🟡, though P5 and rev4 merged them. The integrated review approved at `ae139b0`.
- N11 (Linux timing tests; its owner, M1-31, was dropped) has no status marker.
- X1 contradicts itself (see 3.2), and X3 is still 🟡.
- **Fix:** update the rows with the commit or decision that closed each one, or name an owner.

**5.2 [minor] Several fragile tests have no owner.**
- **Wall-clock bounds in debug tests:**
  - `adversarial_fuzz.rs:247` (<60 s) and `:516` (<120 s, N21)
  - `adversarial_gate.rs:570` (<20 s)
  - `adversarial_m1_18.rs:1694` (<200 ms), `:2025` and `:2393` (<150 ms)
  - `policy.rs:2369` (<10 s)
  - `store.rs:1647` (<200 ms)
- **Also:** the five supervise tests that depend on init reaping within 2 s (D-171).
- **Status:** N16-N19 have owners and D-123 verification evidence (N19 300/300 in the macOS dev-verify). N11, N21 and D-171 don't.
- **Fix:** name an owner per item, or move the bounds behind the perf profile.

**5.3 [minor] The M1-47 handoff change requests aren't logged.** These are the shared MCP rule subject, typed question fields, and async questions that outlive the turn. They aren't in `docs/agents/change-requests.md`, which ends at CR-22. Fix: add them as CR-23 to CR-25, with status.

**5.4 [minor] `spikes/` (4.7 MB) is still in the tree.** Contract §2 says it is deleted at the M1 gate. Fix: delete it in the gate commit, or record that it is kept.

**5.5 [nit] `scripts/doctor`'s `.agents/hooks.json` check still fails in worker worktrees.** This is M1-20 minor 4, carried over. The other D-030 checks are present: tools, gh, synced folder, `git fsck`, conflict copies, agy 1.5.15 plus the policy self-test.

**Skipped tests:** the only `#[ignore]` is `crates/atrium-host/tests/adversarial_supervise.rs:381`, ignored on platforms other than Linux because macOS `/usr/bin/python3` is a stub that re-execs. It's an expected platform limit and hides no defect. No vitest is skipped. No stub or TODO is in shipped code.

## Promise table

Legend: **Δ** = row changed since M1-20.

### PLAN M1 bullets

| # | Promise | Code | Test / check | Verdict | Δ |
|---|---|---|---|---|---|
| 1 | atriumd owns sessions, store and policy; app is a thin client | `crates/atrium-daemon/src/{lib,server,sessions}.rs`, `app/src-tauri/src/bridge.rs` | daemon tests, demo check 8 (daemon kill) | delivered | |
| 2 | Claude Code adapter in the shipped daemon | `atrium-daemon/src/main.rs:123-126`, `atrium-agents/src/claude/` | `tests/binary_adapters.rs`, fixtures 2.1.308 | delivered; live through the app untested (3.1) | Δ |
| 3 | Codex adapter (app-server) | `atrium-agents/src/codex/adapter.rs` | adapter tests, M1-08L recorder, M1-47 fixes | delivered; live through the app untested, X1/X3 open (3.1, 3.2) | Δ |
| 4 | Home chat: stream, markdown, usage | `app/src/chat/*` | vitest 383, demo 1-3 | delivered (fake); live untested | |
| 5 | Approvals, Always rules, deny | `atrium-core/src/policy/*`, `app/src/chat/requests.ts` | demo 2a-2c, rev4 suites | delivered | Δ |
| 6 | Questions (answer / decline) | `app/src/chat/requests.ts:75-84` | demo 3a/3b | delivered (fake); live Claude decline untested | |
| 7 | Inbox, ⌘J / ⌘⇧J | `app/src/App.tsx`, `app/src/ui/jump.ts` | demo 4, 5, 5b | delivered | Δ |
| 8 | Stop, end, resume, stale refusal | daemon sessions, `thread-actions.ts` | demo 7a-7d, `tests/sessions.rs` | delivered (fake); live Resume untested | Δ |
| 9 | Rename, export, archive | `app/src/chat/thread-actions.ts`, `ThreadActions.tsx`, `history/export.rs` | demo 9a/9b/10 | delivered; fake labelled "Claude Code" (2.3) | Δ |
| 10 | Batch approvals | `app/src/chat/batch.ts` | demo 11 | delivered | Δ |
| 11 | Rules editor and list | `RuleEditor.tsx`, `RulesList.tsx`, `ListedRule.invalid_reason` | demo 12a, D-153 tests | delivered | Δ |
| 12 | Settings / Security disclosures (hard-deny list, git config, same-user, no isolation, rev4 §9 text, CR-12 stores) | `app/src/ui/Security.tsx:42,156,180,185,188` | demo 12b | delivered | Δ |
| 13 | Enforcement details (Full / Partial) | `EnforcementDetails.tsx` | demo 13 | delivered | Δ |
| 14 | Notifications plus toggle | `atrium-daemon` upkeep (osascript / notify-send, about lines 241-261) | demo 6a | delivered | |
| 15 | Keep running at login (launchd / systemd) | `atrium-host/src/lifecycle.rs:472-500` | `tests/lifecycle.rs:374-411` | delivered; unit files unprotected (1.1) | |
| 16 | Tray / menu bar | app tray module | macOS manual | partial: Linux unverified (3.4) | |
| 17 | Crash / forced-close / draft recovery | store WAL, app drafts | `live_check.py` (Nov) | delivered, not re-run on the snapshot (3.3) | |
| 18 | Expired / missing login state | adapters, app error view | missing-login tests | partial (2.4) | |
| 19 | Performance §14 | see "§14 per row" below | benches | partial (4.1) | Δ |
| 20 | Optional heavy features off by default | none in M1 | none | out of M1 | |

### Contract normative must / never

| § | Rule | Code | Test / check | Verdict | Δ |
|---|---|---|---|---|---|
| §2 | `unsafe` only in `atrium-host` (+ D-061 `macos.rs`) | `daemon/main.rs:76,101`; `upgrade.rs:115,136` | none | partial (2.2) | Δ |
| §2 | `spikes/` deleted at the gate | `spikes/` present | none | missing (5.4) | |
| §2 | crate dependency direction | core → agents (since contract rev 1) | builds | delivered (note for M2) | |
| §4 | peer verification for App / Dev / Agent roles | `daemon/src/server.rs` | server tests | delivered for debug builds | |
| §4 | designated requirement compiled into release daemons | `main.rs` about lines 115-122, `server.rs:154` | none | missing / undecided (2.1) | |
| §6 | frames length-prefixed; client stream frames rejected; version 2 | `atrium-protocol` framing | protocol tests, `scripts/check-protocol-ts` | delivered | |
| §6 | every wire change has a CR / decision | CR-06/07/13/15/16/18, P4 `UnreadNotice` (serde default), `ListedRule` (D-153), D-177, D-182 | `check-protocol-ts` | delivered; nothing uncovered found | Δ |
| §7 | schema frozen; single `0001_init.sql` | `atrium-core` store migrations | store tests | delivered | |
| §7 | WAL, snapshots, logs under the data dir | `daemon/src/lib.rs:684-700` | store tests | delivered | |
| §8 | session gate: rev 4 "exact, or not established" (Clear / Unread / Exhausted / HardDeny / Store hit) | `atrium-core/src/policy/*` | rev4 suites, integrated review approved at `ae139b0` | delivered | Δ |
| §8 | ledger tickets redeemed once | `ApprovalLedger` | adversarial gate tests | delivered | |
| §8 | `ToolGate::withdraw` (CR-18) | `atrium-agents` gate | tests | delivered | Δ |
| §9 | hard-deny: credentials | policy hard-deny defaults | adversarial suites | delivered (Neon owns depth) | |
| §9 / D-050 | Atrium's own data unreadable; config, service units, app binary unwritable | `daemon/lib.rs:698-700`, `protocol/policy.rs:457-458` | data and daemon exe tested; units and app exe untested | partial (1.1, security) | |
| §9 | Home presets ReadOnly / Ask / FullAccess mapped per provider | `codex/adapter.rs:174-176`, Claude adapter | handshake check `adapter.rs:189` | delivered; Codex `untrusted` survival unverified live (3.2) | Δ |
| §10 | process groups supervised; no orphans | `atrium-host` supervise | `adversarial_supervise.rs` (1 Linux-only ignore) | delivered | |
| §11 | reconnect and replay without loss | daemon replay | perf example: replay 100k in 191-198 ms; demo 8 | delivered | |
| §11 | forced close / crash recovery | store, app | `live_check.py` (Nov) | delivered, not re-run (3.3) | |
| §12 | CSP as specified | `tauri.conf.json:17` | read by me | delivered | |
| §12 | default capabilities only | `capabilities/default.json` | read by me | delivered | |
| §12 | limits mirrored in the app | `app/src/chat/limits.ts` | drift test | delivered | |
| §13 | Location `Home` only; RuleScope Thread / Home / Global | `thread.rs:58`, `policy.rs:263` | tests | delivered | |
| §13 | one process record per session | `sessions.process` | store tests | delivered | |
| §14 | performance gates | benches | see below | partial (4.1, 4.2) | Δ |

### §14 per row

| Row | macOS (`d3864400`, D-196) | Linux | Verdict |
|---|---|---|---|
| TTI | 359.1 / 383.8 ms | 377 / 391 (load 2, no preload), 345 / 362 (load 3.3-4.4, preload), pre-final | macOS delivered; Linux evidence missing under D-111 |
| Idle memory | per-launch medians 83.5-89.7 MiB (one 149.6 MiB spike lasting 2 s) | 151.4-152.5 MiB PSS (M1-14b), pre-final | macOS delivered; Linux old evidence, passes against 165 MB (D-111) Δ |
| Streaming | p99 18 ms; long frames 0-0.1 % | p99 21-22 ms; long frames 0.2-0.4 % (before batching) | macOS delivered under D-196; Linux old evidence |
| Pop-out | none | 71.2 MiB (pre-final) | macOS missing; Linux old |
| Daemon reconnect p95 | 6.53 ms | 3.2-3.8 ms (M1-14a) | delivered; Linux old |
| Daemon idle | 20.8 MiB | 18.4-18.6 MiB (M1-14a) | delivered; Linux old |
| Replay 100k | 191-198 ms | not on final | macOS delivered |
| Keystroke-to-paint p95, first launch after reboot (reported, not gated) | not reported | not reported | missing |

## Notes for M2

These are not M1 defects. They are what M2 stage 1 (D-195: folders, a worktree per thread, checks runner, diff, terminal, commit/push) will need.

- **Location and scope:** `Location` has only `Home` and `RuleScope` is Thread/Home/Global. Folder and worktree locations need new variants, a per-thread cwd, and policy subjects scoped to the worktree root.
- **Process records:** `sessions.process` holds one record per session. A checks runner and a terminal need several records per thread, each with its own process group.
- **Terminal input:** the terminal needs client stream frames. `FrameKind::Stream` is reserved and client stream frames are rejected today, so that needs a CR and a protocol bump.
- **Schema:** once Atrium holds real user data, schema changes must be new migrations, not edits to `0001_init.sql`.
- **Daemon trust:** the app doesn't authenticate the daemon (see 1.1). Consider having the app check the daemon's identity before M2 adds commit and push.
- **Executable protection:** install a stable Atrium outside the shared build folder. Protecting the daemon executable and rewriting the cdhash identity on each build is fragile in daily use, as is trusting the perf-build dev identity.
- **Codex:** `untrusted` may go away. The handshake fails closed, so plan the replacement mapping. Codex hooks and the trusted-only list refinement are still open.
- **Presets:** Careful/Normal/Trusted have no written semantics and no tests beyond the Home mapping. Specify them before worktrees widen the write surface.
- **Crate dependencies:** `atrium-core` depends on `atrium-agents` for `ToolGate`/`ToolCheck`/`BoxFuture`. Moving those traits into protocol or a small shared crate would keep core free of provider code.
- **Policy size:** about 44.7k non-test lines, plus about 21k test lines in core/policy. `DefaultPolicy` and `VirtualResolver` (`engine.rs`) are used only by tests. Plan maintenance ownership, and consider pruning or moving the test-only engine.
- **Notifications:** they use osascript/notify-send, not notify-rust. That's fine, but M2's check-result notifications will make it a hot path.

## Evidence

**Relied on, not re-run (read-only rules):**
- `docs/agents/reviews/dev-verify-macos-2026-12-02.md`: fmt, clippy, protocol-ts, workspace 1193 passed / 0 failed / 1 ignored, typecheck, vitest 383, build, demo 27/27, N19 300/300.
- Linux verification at `0492247` (D-193); Linux real-home demo (D-188).
- `docs/spikes/M1-macos-checks.md`, final section (D-196); M1-14a and M1-14b reports.
- `reviews/rev4-integrated-review-round4.md` (approve at `ae139b0`).
- `decisions.md` (D-050, D-061, D-072, D-111, D-120, D-123, D-153, D-171, D-177, D-182, D-188 to D-199); `change-requests.md`; `m1-must-fix.md`; session logs up to 2026-12-02-1.

**Checked myself, by reading code, grep and git:**
- Adapter registration in `main.rs`.
- Peer identity paths (`main.rs`, `server.rs:154`, `bridge.rs:311`, `lib.rs:916`).
- `protected_paths` against the lifecycle unit paths and the `atrium-self` text, plus the absence of tests for them.
- Exposure of the FullAccess wire path.
- `unsafe` sites.
- `fake.rs` and the export labels.
- Codex preset mapping and handshake.
- Protocol and schema diffs since the freeze, and that each change has CR or decision coverage.
- CSP and capabilities; the limits mirror.
- The ignored and skipped test inventory and the wall-clock bounds.
- The bench scripts' gate logic.
- The demo check list, and the UI files for each M1-20 gap.
- `scripts/doctor`; `spikes/` size.
- That the snapshot's code equals `d3864400`.

Nothing was built, run or executed.

**Written by my provider (Anthropic), reviewed at the same strictness:**
- Protocol and contract code (orchestrator Opus / Fable).
- M1-05 daemon (Fable), including `lib.rs` `protected_paths`, which is finding 1.1.
- M1-09a / M1-09b UI (Fable / Opus); M1-07 Claude adapter (Sonnet / Opus); M1-07c.
- M1-14a / M1-14b benches (Sonnet / Opus), including the bench scripts in 4.2.
- M1-18; M1-23 UI gaps (Opus); P2 and P5 rounds 2-14 (Opus).
- M1-45, M1-46, M1-48 (Sonnet); M1-47 (Opus), including its unlogged CRs (5.3).
- `fake.rs` (M1-05 / CR-13), which is finding 2.3.
- Many task reviews.

Not written by Anthropic: the daemon `unsafe` PATH change (2.2), by Hydrogen in M1-22.
