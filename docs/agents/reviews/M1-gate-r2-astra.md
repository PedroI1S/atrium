<!-- Reviewer: GPT-6 Astra via codex exec, read-only. M1 gate review round 2 (D-228), dev @ 4d4783f. 2026-12-09. -->

# M1 gate review, round 2: Astra

## Verdict

**Pass with conditions.** On `4d4783f`, the M1 architecture remains intact, the three round 1 blocker cases have regression coverage, and the revised directory-change and Unread rules are enforced before automatic Allow. I found no new security escalation or M1 route into an M2 panic stub. This is **not sign-off**: Pedro’s live/macOS checks and policy confirmations remain outstanding; the unreported §14 measurements need evidence or an explicit disposition; M0 spike cleanup remains pending; and the live-demo instruction below needs correction. M3 is only partially fixed: MCP environment values no longer enter Codex argv, but arguments still do. M1 supplies no MCP servers, so that residual is not reachable through its Home launch path.

## Round 1 findings

“Fixed” below means supported by source and named tests, relying on the supplied verification rather than a run by this reviewer.

| ID | Status and evidence |
|---|---|
| **B1** | **Fixed.** Literal-tilde provenance survives quote removal: `crates/atrium-core/src/policy/model.rs:250`, `policy/v4/lex.rs:1208`. Tests: `m1_gate_bypasses.rs:210` (`b1_leading_empty_quotes_make_tilde_literal_credential_read`), `:226`, `:280`. |
| **B2** | **Fixed.** Key/value operands resolve using recorded unit cwds and feed resolved targets into checking: `crates/atrium-core/src/policy/v4/evaluate.rs:1738`. Tests: `m1_gate_bypasses.rs:338`, `:358`, `:374` cover dot components, quoted tilde, Atrium data and device aliases. |
| **B3** | **Fixed under the amended promise.** Cwd resolution and last-known-cwd checking are retained; directory changes cannot automatically Allow: `crates/atrium-core/src/policy/v4/paths/command.rs:2486`, `evaluate.rs:769`, `:961`. Tests: `m1_gate_bypasses.rs:502`, `:521`, `:544`, `:571`; the permission-dependent case skips its assertion when run with privileges that can enter the directory. |
| **M1** | **Fixed.** Service entries, targets, Linux drop-ins and the app are protected: `crates/atrium-daemon/src/lib.rs:786`. Tests: `protected_service_files.rs:146`, `:151`, `:196`, `:219`, `:288`, `:323`, `:389`. The large-folder ordering regression is also covered. |
| **M2** | **Fixed.** Codex inspects system/project hooks, treats unknown shapes as uninspected, and refreshes between turns: `crates/atrium-agents/src/codex/settings.rs:81`, `:388`; `adapter.rs:2498`. Tests: settings tests at `:984`, `:1056`, and `codex_adapter.rs:1234`. |
| **M3** | **Partially.** Environment values use the child environment and `env_vars` names: `crates/atrium-agents/src/codex/adapter.rs:210`, `:499`; test `codex_adapter.rs:1008`. **Arguments remain in argv** at `adapter.rs:494`; a documentation restriction replaces their former secret-bearing use. M1 passes `mcp_servers: Vec::new()` at `crates/atrium-daemon/src/sessions.rs:355`. Live `env_vars` forwarding remains unverified. |
| **M4** | **Fixed by recorded deferral.** D-200/D-202 move compiled release identity to M8; `docs/contracts/m1.md` §4 and `app/src-tauri/src/bridge.rs:314` now agree. Release rejection remains intentional; this is not an implemented release identity. |
| **M5** | **Pedro-run item.** No recorded real-provider walkthrough through the app closes D-072. Run the live procedure below with both providers, including approval/deny/Always, questions, resume, daemon recovery, export and provider probes. M2’s adapter-level spike does not close this. |
| **M6** | **Partially.** D-200 waives Linux reruns; D-203 supplies the missing macOS pop-out measurement. Latest-snapshot macOS verification remains Pedro’s. Keystroke-to-paint p95 and first launch after reboot remain unreported, with no harness or recorded waiver. |
| **m1** | **Fixed.** Aggregate path bytes and command cwd bytes are capped: `crates/atrium-core/src/policy/gate.rs:188`, `v4/evaluate.rs:3170`. Tests: `m1_gate_bypasses.rs:595`, `:626`. |
| **m2** | **Fixed.** Home-local settings and unreadable managed sources are recorded: `crates/atrium-agents/src/claude/settings.rs:111`, `:223`. Tests: `:905`, `:960`, plus the MDM-plist test. |
| **m3** | **Fixed.** Temporary MCP directories are created non-recursively, retry taken names and verify permissions: `crates/atrium-agents/src/claude/adapter.rs:2105`. Test: `:3044`, `a_folder_already_at_the_chosen_path_is_never_reused`. |
| **m4** | **Fixed.** Answering an approval through the question API is refused: `crates/atrium-core/src/policy/ledger.rs:238`. Tests: `core/tests/ledger.rs:922`, `daemon/tests/sessions.rs:355`. |
| **m5** | **Fixed for the reported resource-bound defect.** Refusal tasks are bounded; verified apps can wait fairly for a slot: `crates/atrium-daemon/src/server.rs:75`, `:130`. Tests: `socket.rs:249`, `:285`. This does not promise availability against unlimited same-user interference. |
| **m6** | **Fixed.** Export-redaction and external-hook/rule limits appear in `app/src/ui/Security.tsx:195`; rendering assertion in `security.test.ts:99`. |
| **m7** | **Fixed at M1 call sites.** Environment mutation moved to `crates/atrium-host/src/process.rs:14`, called before the runtime at `daemon/src/main.rs:56`; upgrade-test signal handling uses the host helper at `process.rs:53`. Existing binary-adapter and upgrade tests cover the callers. |
| **m8** | **Fixed for display/export.** Native-id tagging distinguishes synthetic sessions: `crates/atrium-core/src/history/export.rs:983`, `app/src/ui/ThreadCard.tsx:24`. Tests: `core/tests/history.rs:1671`, `daemon/tests/sessions.rs:1409`. The stored provider enum remains Claude intentionally; the agent label no longer does. |
| **m9** | **Fixed.** Startup failure retains Claude’s bounded, cleaned diagnostic instead of replacing it with “provider error”: `crates/atrium-agents/src/claude/normalizer.rs:1333`. Tests: `claude_normalizer.rs:1353`, `a_start_that_fails_with_a_result_error_uses_its_message`, and the startup-error golden fixture. |
| **m10** | **Pedro-run item.** The contradictory X1 text is corrected and ownership recorded: `docs/agents/m1-must-fix.md:86`, `:88`, D-200. Native file-change denial, reachable `grantRoot` behavior and MCP forwarding still require the specified live checks. |
| **m11** | **Pedro-run item.** Run `live_check.py` and `chat_check.py` on macOS at this snapshot, commands below. Linux reruns are explicitly waived by D-200. |
| **m12** | **Not fixed; waived for M1.** KDE tray verification remains absent. D-200 explicitly moves the run to the M2 stage 1 gate; it is not a new M1 blocker. |
| **m13** | **Fixed.** Validity checks, per-platform gates, integer frame shares, load checks and pop-out windows are implemented: `app/scripts/stream_bench.py:48`, `:62`; `startup_bench.py:71`, `:253`, `:455`. Tests: `test_stream_bench.py`, `test_startup_bench.py`; M1-55 round 2 records verification. |
| **m14** | **Fixed for the listed round 1 rows.** `docs/agents/m1-must-fix.md:86`, `:145`, `:193`, `:224` record closures or remaining owners. Documentation inspection; no executable test applies. |
| **m15** | **Fixed as an ownership finding.** N22 assigns the remaining timing/reaping failures to the orchestrator’s verification task: `docs/agents/m1-must-fix.md:31`; N21’s raised bound is recorded at `:32`. Timing sensitivity itself has not been eliminated. |
| **m16** | **Fixed.** CR-23–CR-25 are recorded at `docs/agents/change-requests.md:285`, `:289`, `:293`. Documentation inspection. |
| **m17** | **Not fixed yet.** M0 spike sources remain; D-200 schedules deletion in the gate commit. Preserve the separately authorized M2S1 spike/evidence under D-222 rather than deleting all of `spikes/` indiscriminately. |
| **n1** | **Fixed.** `PLAN.md:162` now specifies Codex `untrusted`, matching the contract and adapter. Documentation inspection. |
| **n2** | **Fixed.** `docs/spikes/M1-macos-checks.md` distinguishes MiB from decimal MB; the revised scripts label and convert units. Supported by M1-55’s script tests and report. |
| **n3** | **Fixed.** `scripts/doctor:103` restricts the worker-hook prohibition to the main checkout. Inspection confirms the git-dir/common-dir condition; doctor was not executed. |

## Findings

### Gate procedure

**1. [minor] The live demo asks for “Always” on a deliberately non-rememberable command.**

- **Case:** In Home, follow `docs/demos/M1-demo.md:34`: request `echo hello > /tmp/atrium-live-demo.txt`, then select **Always in Home**. The expected option is unavailable: a file output redirect is not harmless for rule matching.
- **Evidence:** [M1-demo.md:34](/home/rodrigo/atrium-wt/M1-gate-r2/docs/demos/M1-demo.md:34); [rules.rs:1499](/home/rodrigo/atrium-wt/M1-gate-r2/crates/atrium-core/src/policy/v4/rules.rs:1499); [model.rs:357](/home/rodrigo/atrium-wt/M1-gate-r2/crates/atrium-core/src/policy/model.rs:357). The policy correctly returns no remember matcher for this redirect.
- **Fix:** Use a literal, simple writer for the Always step, for example `touch /tmp/atrium-live-demo-always.txt`, then repeat exactly that command. Retain the redirected command for Allow once if desired. Do not relax policy to make the checklist pass.
- **Verification input:** In a fresh Home thread, request: `Run exactly: touch /tmp/atrium-live-demo-always.txt`. Select **Always in Home**, repeat the request, and confirm the stored exact rule and absence of a second Atrium approval.

No new architecture or security findings. The residual M3 issue is reported under its existing identifier, not duplicated here.

## Promise table

**Δ means the verdict changed since round 1’s Astra table.** “Delivered” uses the supplied test results and cited prior evidence; it does not imply a new live run. Paths below are relative to the repository.

### PLAN M1 and the round 1 UI rows

| Promise | Code anchor | Test/check | Round 2 verdict |
|---|---|---|---|
| Cargo workspace; daemon owns sessions, store and policy | `Cargo.toml`; `crates/atrium-daemon/src/lib.rs:864` | Workspace verification; daemon suites | Delivered |
| Protocol and generated TS | `crates/atrium-protocol/src/lib.rs:35`; `bindings/protocol.ts` | Serde suites; `scripts/check-protocol-ts` | Delivered; version **3**, authorized by D-222 |
| SQLite store | `crates/atrium-core/src/store/mod.rs:190` | `core/tests/store.rs` | Delivered |
| Detached start, single instance, crash reaping | `app/src-tauri/src/bridge.rs:287`; `daemon/src/upkeep.rs:41` | Lifecycle, recovery and binary tests | Delivered |
| Thin client and Tauri shell | `app/src-tauri/src/bridge.rs:219`; `crates/atrium-client/src/lib.rs:132` | Client/bridge tests; demo | Delivered |
| Claude Code in shipped daemon | `crates/atrium-daemon/src/main.rs:123`; `agents/src/claude/adapter.rs` | `binary_adapters.rs`; Claude fixtures | Delivered; live app integration untested |
| Codex app-server adapter | `crates/atrium-agents/src/codex/adapter.rs:158` | Codex suites; M1-08L | Delivered; live app integration/X1/X3 incomplete |
| Home chat, streaming, Markdown and usage | `app/src/chat/transcript.ts:144`; `markdown.ts` | Vitest; demo 1–3 | Delivered with synthetic evidence; live untested |
| Approval queue, Allow, Deny, Always | `crates/atrium-core/src/policy/gate.rs`; `app/src/chat/requests.ts` | Ledger/gate suites; demo 2 | Delivered; live checklist correction required |
| Question answer and decline | `app/src/chat/requests.ts`; `core/src/policy/ledger.rs:238` | Question/withdraw suites; demo 3 | Delivered; live Claude continuation untested |
| Thread state machine | `crates/atrium-core/src/attention/mod.rs:47` | `core/tests/attention.rs` | Delivered |
| Inbox, ⌘J and ⌘⇧J | `app/src/chat/inbox.ts`; `app/src/ui/jump.ts` | Vitest; demo 4–5 | Delivered |
| Stop, end, resume and stale refusal | `crates/atrium-daemon/src/sessions.rs` | Sessions/recovery suites; demo 7 | Delivered; real-provider app resume untested |
| Rename, export and archive | `core/src/store/writer.rs:552`; `history/export.rs:75` | History/session tests; demo 9–10 | **Δ Delivered; synthetic labeling fixed** |
| Batch approvals | `app/src/chat/batch.ts` | Vitest; demo 11 | Delivered |
| Rule editor/list, invalid stored rules | `app/src/ui/RuleEditor.tsx`; `core/src/policy/v4/rules.rs` | Rules suites; demo 12a | Delivered |
| Security disclosures | `app/src/ui/Security.tsx:42`, `:195` | `security.test.ts:99`; demo 12b | Delivered; added export/hooks limits |
| Enforcement details | `app/src/ui/EnforcementDetails.tsx` | Enforcement tests; demo 13 | Delivered |
| Native notifications and toggles | `crates/atrium-daemon/src/upkeep.rs`; `core/src/attention/mod.rs:209` | Recording notifier tests; demo 6 | Delivered |
| Keep running at login | `crates/atrium-host/src/lifecycle.rs`; `daemon/src/lib.rs:786` | Lifecycle and protected-service tests | **Δ Delivered; service/app protection fixed** |
| Tray/menu bar | `app/src-tauri/src/tray.rs` | Prior macOS manual evidence | **Δ Delivered on macOS; Linux verification waived by D-200** |
| Forced-close/crash/draft recovery | Client state, app persistence and store WAL | `live_check.py`, `chat_check.py` | Delivered; current macOS rerun pending |
| Missing/expired login failure state | `agents/src/claude/normalizer.rs:1333` | Startup-error golden and normalizer tests | **Δ Delivered for supplied diagnostics; live expired-login check pending** |
| Native IDs per incarnation | `crates/atrium-core/schema/0001_init.sql`; session writer | Store/history/session suites | Delivered |
| Markdown/JSONL export and daily snapshots | `core/src/history/export.rs:75`; `daemon/src/upkeep.rs:190` | History/store tests; demo exports | Delivered |
| Performance | Bench scripts and daemon perf example | Platform evidence below | Partial |
| Optional later heavy features | PLAN milestones; dormant M2 declarations | Dependency/call-site inspection | Out of M1; declarations do not enable them |

### Contract conformance: M1 §§2–13

Each row states the normative obligation being assessed; related clauses share a row where the same mechanism and evidence establish them.

| Obligation | Code anchor | Test/check | Verdict |
|---|---|---|---|
| §2: no M1 dependence on spike crates | Root workspace/dependency declarations | Manifest inspection; workspace build evidence | Delivered |
| §2: remove M0 spikes at gate | `spikes/`; D-200 | Tree inspection | Missing until gate cleanup |
| §2: no remaining M1 implementation/test stubs | Stub/ignore inventory below | Source scan | Delivered; M2 stubs excluded by D-222 |
| §2: unsafe confined to host, plus D-061 macOS exception | `host/src/process.rs:14`; `daemon/src/main.rs:56` | Unsafe-site inspection; existing caller tests | **Δ Delivered at M1 call sites** |
| §2: crate ownership/dependency boundaries | Crate manifests; `core/src/lib.rs` | Manifest/diff inspection | Delivered; core→agents remains an M2 maintenance note |
| §3: session-scoped probe/descriptor and changes | `agents/src/codex/adapter.rs:2498`; Claude refresh | Adapter/probe tests | Delivered |
| §3: Full requires complete coverage, known version and inspected configuration | Protocol enforcement types; adapter descriptors | Enforcement/settings suites | Delivered |
| §3: unreadable/unknown configuration downgrades coverage | `codex/settings.rs:388`; `claude/settings.rs:111` | New hooks/managed-settings tests | Delivered after round 1 fixes |
| §3: coverage, policy and isolation remain distinct | `app/src/ui/EnforcementDetails.tsx`; `Security.tsx` | Enforcement/Security tests | Delivered |
| §4: fixed role, verified App, failed identity refused | `daemon/src/server.rs:145` onward | Socket/peer/adversarial suites | Delivered for supported development/perf operation |
| §4: compiled release identity | `daemon/src/main.rs:117` | D-200/D-202; refusal behavior | **Δ Out of M1 until M8; release refuses App** |
| §4: Dev gated; Agent rejected; authority checked | `daemon/src/server.rs`; `protocol/src/wire.rs` | Socket/adversarial tests | Delivered |
| §4: disclose same-user/no-isolation limit | `app/src/ui/Security.tsx:185` | Security rendering test | Delivered |
| §5: ledger is sole request-status authority | `core/src/policy/ledger.rs`; `store/requests.rs` | Ledger/store suites | Delivered |
| §5: pending limit, exact binding and one-use redemption | `core/src/policy/gate.rs`; `ledger.rs` | `ledger.rs:260`, `:276`, `:627`, `:840` | Delivered |
| §5: expire on turn/session/restart; stale keys refused | `daemon/src/upkeep.rs:41`; ledger | Ledger/recovery/withdraw suites | Delivered |
| §5: atomic remember; expired requests never revived | `core/src/policy/ledger.rs:199` | `ledger.rs:524`, `:806` | Delivered |
| §5: remember only eligible literal calls | `core/src/policy/v4/rules.rs:1467` | Rule/ledger suites | Delivered; demo text disagrees, finding 1 |
| §5: recheck policy/path changes at redemption | `core/src/policy/gate.rs` | `ledger.rs:744`; adversarial gate tests | Delivered |
| §5: approval/question types cannot cross-resolve | `core/src/policy/ledger.rs:238` | `ledger.rs:899`, `:922` | Delivered after m4 |
| §6.1: incarnations, ordered normalized events, user messages | Protocol agent types; adapters/store writer | Golden, consistency and store suites | Delivered |
| §6.1: inline/delta limits and verified reconstruction | `core/src/history/export.rs`; app transcript | History and transcript suites | Delivered |
| §6.1: bounded output, diagnostics, raw records; context separate from usage | Adapter normalizers; protocol limits | Normalizer/fixture suites | Delivered |
| §6.2: framed/versioned protocol and mismatch refusal | `protocol/src/lib.rs:35`; daemon/client codecs | Protocol/socket suites | **Δ Delivered with authorized v3, replacing v2** |
| §6.2: control priority, bounded queues, subscription-local lag | Daemon connection/hub; client state | Socket backpressure/replay tests | Delivered |
| §6.2: replacement subscriptions and cursor validation | `daemon/tests/socket.rs:351`, `:500` and corresponding server paths | Named tests | Delivered |
| §6.2: daemon-owned MCP configuration and stored resume parameters | `daemon/src/sessions.rs:355` | Sessions tests | Delivered; M1 MCP list empty |
| §6: public/wire changes have authorization | Protocol additions; CR-23–25; D-202/D-222 | Diff against round 1 | Delivered; no uncovered change identified |
| §7: atomic append/projections, one writer, WAL and bounded readers | `core/src/store/writer.rs:392`; `store/mod.rs:190` | Store suites | Delivered |
| §7: storage-full refusal with cleanup/recovery retained | Store writer; `daemon/src/upkeep.rs:147` | Disk-full/store/daemon tests | Delivered |
| §7: transactional numbered migration, failure refuses startup | `core/src/store/migrate.rs:16`, `:40` | Migration rollback tests | Delivered; only 0001 registered |
| §7: daily idle snapshots, 0600, last seven | `core/src/store/snapshot.rs:46`, `:65`; `daemon/src/upkeep.rs:190` | Snapshot/store tests | Delivered |
| §8: pure state machine, sticky terminal states and unverified cleanup | `core/src/attention/mod.rs:47` | Attention tables; recovery suites | Delivered |
| §8: inbox ranking, oldest attention, assistant-only unread | `core/src/attention/mod.rs:172`; store projections | Attention/store tests | Delivered |
| §8: daemon notifications grouped, throttled, focus-aware and configurable | `core/src/attention/mod.rs:209`; daemon upkeep/hub | Notification tests; demo | Delivered |
| §9/D-050: data unreadable; config/service/app unwritable | `daemon/src/lib.rs:786` | `protected_service_files.rs` | **Δ Delivered for the corrected installation paths** |
| §10: lock before stale socket removal; detached daemon; private logs | Host lifecycle; bridge startup | Lifecycle/start-refusal tests | Delivered |
| §10: identity-checked graceful/forced replacement | `app/src-tauri/src/upgrade.rs` | Upgrade tests; current macOS run pending | Delivered with existing M1 replacement mechanism |
| §10: process groups, verified cleanup, bounded termination | `crates/atrium-host/src/supervise.rs` | Supervise/adversarial suites | Delivered; one macOS-specific test limitation |
| §10: closing events survive backpressure | Adapter terminal-tail paths | Adapter saturation/withdraw tests | Delivered |
| §11: one client; bounded per-window delivery and resync | `client/src/state.rs:66`; `app/src-tauri/src/bridge.rs:219` | Client/bridge tests | Delivered |
| §11: commands use invoke; windows cannot stall each other | `app/src-tauri/src/bridge.rs:86`, `:164` | Bridge/client suites | Delivered |
| §11: crash/forced-close/draft recovery tested | App persistence and daemon recovery | GUI scripts | Delivered, current macOS rerun pending |
| §11: transcript memory bound and paging | `app/src/chat/transcript.ts:144` | Transcript tests; streaming report | Delivered |
| §11.1: runtime tokens, native alpha, accessibility and Linux opacity | Theme/window modules; `macos.rs` | Theme/window tests; prior GUI checks | Delivered |
| §12: Markdown never injects model HTML | `app/src/chat/markdown.ts` | `markdown.test.ts` | Delivered |
| §12: permitted links only; resolved in-folder file reveal | `app/src-tauri/src/links.rs:26`, `:79` | Scheme and symlink tests at `:160`, `:203` | Delivered |
| §12: bounded raster images, no inline SVG, remote images opt-in | Markdown/image rendering | Markdown security tests | Delivered |
| §12: fixed CSP/capabilities; no agent-selected command/window authority | `app/src-tauri/tauri.conf.json:17`; capabilities | Configuration inspection; content tests | Delivered |
| §13: native session history; damaged messages marked, never patched | `core/src/history/export.rs:75` | History tests | Delivered |
| §13: exclusive 0600 export, redaction and credential-safe Debug | History file/redaction code; adapter config types | History/Debug tests; D-199 save check | Delivered; redaction limit now disclosed |
| §13: synthetic export identity | `core/src/history/export.rs:983` | `history.rs:1671`; `sessions.rs:1409` | **Δ Delivered** |
| M1 Home/scopes/process-record behavior survives M2 additions | `daemon/src/commands.rs:173`, `:222`, `:676`; `sessions.rs:310` | Source tracing; unchanged M1 suites | **Δ Delivered for M1; new workspace functionality dormant** |

### Policy rev 4 normative obligations

| Obligation | Code/test evidence | Verdict |
|---|---|---|
| §1: TooLarge → HardDeny → winning Deny → hard-link Ask → Exhausted Ask → authorization | `crates/atrium-core/src/policy/v4/evaluate.rs:89`; evaluator/section-10 suites | Delivered |
| §1: discovered hits survive doubt/exhaustion; exhaustion creates no hit | Outcome accumulation and `decide_recorded` at `evaluate.rs:256`; adversarial budget suites | Delivered within the recorded model and exceptions |
| §2/D-218–219: directory changes ask in every setting and cannot be remembered | `evaluate.rs:961`; `evaluate/dir_scan.rs`; `m1_gate_bypasses` and `m1_57_follow_ups` | **Δ Delivered under the amended policy** |
| §2/D-223–225: every subject’s uncovered Unread part asks without remember | `evaluate.rs:148`; `rules.rs:1287`; `m1_57_follow_ups.rs:1459`, `:1563` | **Δ Delivered; Any/FullAccess no longer authorize these parts** |
| §2/D-224: only a naming prefix/exact rule covers Unread(program) | `evaluate.rs:294`; rule coverage/pinning tests | Delivered; explicit exception retained |
| §2: best-effort checks add blocks; stated shell/config/time assumptions remain limits | `evaluate.rs` hook construction and restored `dev` pass; Security assumptions | Delivered against the revised promise |
| §§3–4: provenance, closed words/redirects/wrappers, bounded nesting, unknown forms Unread | `v4/lex.rs`; `model.rs:250`; units/lexer suites | Delivered; B1 fixed |
| §5: literal resolution, aliases, deepest ancestor, canonical identities and doubt | `v4/paths/resolve.rs`; `sensitive.rs`; P2/adversarial suites | Delivered |
| §5: exact versus variant glob results; selectors distinct from filters | `v4/paths/glob.rs`; `command.rs:2761`; section-10/P2 suites | Delivered |
| §5: recursive protected roots, followed-link behavior and bounded hard-link exception | P2 resolver/sensitive checks; adversarial suites | Delivered within stated exceptions |
| §5: cwd uncertainty retains last-known hard-deny checks | `evaluate.rs:769`; `paths/command.rs:2486`; B3 regressions | **Δ Delivered under D-201/D-206/D-218** |
| §5: earlier/concurrent writers and derived destinations produce Unread | Tool effects and P2; section-10 rows 18/21/22 | Delivered |
| §6: normative tool roles, unknown flags, program pinning and Home guards | `v4/tools.rs`; tool/rule suites | Delivered; recorded post-M1 precision work remains |
| §7: scoped precedence, best-effort Deny, no plain-Unread Allow coverage | `v4/rules.rs:1136`, `:1287`; `m1_57_follow_ups.rs:1563` | **Δ Delivered with revised Any-rule behavior** |
| §7: invalid code-runner rules rejected; invalid stored rules inert | Rule validator; daemon creation validation | Delivered |
| §7: canonical path scopes; eligible exact remembered rules only | `v4/rules.rs:1467`; rule/ledger suites | Delivered |
| §8: size caps, shared charged compute, filesystem caps and retained Deny | `gate.rs:188`; evaluator/model budgets; adversarial suites | Delivered for reviewed changes; see M2 performance notes |
| §9: Unread/Exhausted notice and no Always | `evaluate.rs:315`; request UI; `ledger.rs:991` | Delivered |
| §9: disclosed assumptions and best-effort hard-deny scope | `app/src/ui/Security.tsx:42` | Delivered; wording still follows §9’s prescribed text |
| §13: examples and independent adversarial boundaries | `policy_rev4_section10.rs`, adversarial suites, two gate regression suites | Delivered using supplied Linux verification |

### §14 performance evidence

D-200 explicitly accepts older Linux evidence for M1. It does **not** turn absent measurements into measured results. The December 3 macOS bench report is newer than the last complete macOS verification, but still predates this snapshot.

| Row | macOS evidence | Linux evidence | Verdict/change |
|---|---|---|---|
| TTI, 30 warm launches | Dec 3: median **363 ms**, p90 **387 ms**; spawn→TTI 371 ms | Older runs; no qualifying D-111 measurement | **Δ macOS measured; Linux evidence exception D-200** |
| Idle app memory | Dec 3: worst launch median **97.2 MB**; 188.4 MB spike lasted 2 s | Older 151.4–152.5 MiB private PSS, below 165 MB | Measured historically; Linux rerun waived |
| Streaming | Dec 3: p99 **18 ms**; long-frame share **0–0.056%** | Older p99 21–22 ms; long frames 0.2–0.4% | Measured using whole-ms rAF reading; Linux rerun waived |
| Streaming memory | Dec 2 WebContent 520–538 MiB; Dec 3 app+webviews 646.0–712.6 MiB | Earlier reports, not current snapshot | Reported; these are different aggregates |
| Pop-out cost | Dec 3: **+36.7 MiB**, five launches | Older **+71.2 MiB** | **Δ Missing macOS row closed by D-203** |
| Reconnect p95 | Dec 2: **6.53 ms** | Older 3.2–3.8 ms | Historical pass; current macOS rerun pending |
| Daemon idle | Dec 2: **20.8 MiB** after close/idle | Older 18.4–18.6 MiB | Historical pass |
| Replay 100k | Dec 2: **191–198 ms** | No current evidence | Reported on macOS; Linux rerun waived |
| Keystroke→paint p95 | Absent | Absent | Missing; D-200 leaves disposition open |
| First launch after reboot | Absent | Absent | Missing; D-200 leaves disposition open |

## Notes for M2

- **No M1 panic-stub reachability found.** New daemon commands return `not_implemented` errors. Startup calls the M2 recovery placeholder, but it is an explicit no-op returning `Ok(())`, not a panic. I found no M1 caller of `Store::workspaces`, new git/check implementations, PTY APIs or new daemon-identity helpers.
- **Migration 0002 is dormant.** `store/migrate.rs:16` registers only 0001. The 0002 file includes additive `ALTER TABLE threads` statements, but they are not executed on this snapshot. M1 tables and rows therefore remain unchanged.
- **New policy types fail closed at the M1 boundary.** Workspace rule creation and remembering are rejected by daemon commands; stored workspace scopes do not match; the ledger’s direct fallback narrows a workspace remember to its thread. Home sessions pass `folder: None`, empty `git_dirs`, and no workspace ID.
- **Protocol v3 is an authorized change, not an uncontracted drift.** M1 fields keep their defaults/omission behavior. Actual client stream handling, workspace operations and daemon authentication remain M2 implementation work.
- Preserve the separation between M1 session process records and M2’s multi-owner process lifecycle. New process records must not weaken existing recovery or approval expiration.
- Keep core→agents coupling and the two policy readings under explicit maintenance ownership. D-223 substantially reduces automatic-allow exposure; it does not make exact parsing, budget accounting or retained hard-deny behavior trivial.
- M1-57’s handoff still identifies exact-HardDeny precision and incremental cwd-cost follow-ups. Do not describe those as completed merely because the affected calls now ask.
- MCP secrets should use environment values. The surviving argv argument channel needs an explicit resolution before secret-bearing MCP arguments become a supported configuration.
- M2’s move-in remains separate from this gate. The spike’s approval rate and background-worker behavior are M2S1-16 inputs, not evidence that the real-provider M1 app walkthrough passed.

## Evidence

**Read-only scope.** I used source/document reads, searches, `git log`, `git diff` and related inspection only. No files were changed or created; no build, test, benchmark, app, provider or doctor command was executed.

**Verification relied upon:**

- Supplied snapshot verification: Linux Rust 1.99.1 and 1.100.1; **1,434 passed / 0 failed / 201 ignored**, fmt, clippy, protocol TS check, Vitest **383 + 41 todo**, and build.
- `dev-verify-macos-2026-12-02.md`: prior complete macOS verification and N19 repetition evidence.
- D-199: save-dialog manual check.
- D-200/D-202/D-203: accepted deferrals, Linux exception and macOS pop-out evidence.
- M1-53 round 2, M1-54 rounds 1–4, M1-55 round 2, M1-56 review, M1-57 round 6, M1-58 round 3, and M2S1 contract-code round 2.
- Round 1 combined/security/architecture reports, both M1 contracts, relevant PLAN scope, status rows and decision trail. **The snapshot’s decision log ends at D-227; no D-228 entry was present.**

**Direct source checks:** round 1 regression implementations/tests; policy decision precedence, directory-change floor, program-rule exception and lower-ranked Deny preservation; service/app protection; adapter configuration and MCP transport; ledger type isolation; socket bounds; synthetic export labels; diagnostic propagation; benchmark verdict logic; migration registration; M2 call sites and fail-closed boundaries; protocol changes; ignore/TODO inventory; doctor’s worktree condition.

**Skipped-test inventory:**

| Rust group | Ignored tests | Reason/owner |
|---|---:|---|
| `atrium-git` | 40 | M2S1-02 |
| `atrium-checks` | 22 | M2S1-03 |
| Host PTY/supervise | 8 | M2S1-04 |
| Core store | 19 | M2S1-05 |
| Core policy | 4 | M2S1-06 |
| Daemon workspaces/worktrees/git/sessions/checks/recovery | 43 | M2S1-07a |
| Daemon streams/terminals | 19 | M2S1-07b |
| Core attention | 3 | M2S1-08 |
| Host daemon-peer/client/Tauri bridge | 23 | M2S1-09 |
| Protocol serde | 4 | M2S1-13a |
| Core/daemon adversarial | 16 | M2S1-13b |
| **Total on Linux** | **201** | Explicit M2 contract test stubs |
| Additional non-Linux conditional ignore | **1** | `host/tests/adversarial_supervise.rs:381`: `/usr/bin/python3` re-exec prevents the intended leader-identity fixture |

The **41 Vitest TODOs** are workspace views 11, changes 8, checks 7, terminal 10 and terminal adversarial 5, each assigned to its M2 task. No skipped M1 Vitest test was found. Permission-denied fixture branches additionally skip when executed as root; that is distinct from `#[ignore]`.

N16–N19 have recorded fixes and owners; N21’s bound change is D-192/M1-50. N22 assigns remaining timing/reaping failures to the orchestrator’s verification task, with load reported. Doctor contains the D-030 preflight and corrected worker-worktree hook check.

**Runs still needed from Pedro/orchestrator, not performed here:**

```text
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
scripts/check-protocol-ts
pnpm --dir app typecheck
pnpm --dir app test
pnpm --dir app build

/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/m1_demo.py
/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/live_check.py
/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/chat_check.py
/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/startup_bench.py
/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/stream_bench.py --runs 3
cargo run --profile perf -p atrium-daemon --example perf
```

For the live app walkthrough, use an isolated Atrium data directory and both actual providers. Exercise `touch /tmp/atrium-live-demo-always.txt` for Always; a separate literal write for Deny; Claude question answer/decline; stop/end/resume; killing only that isolated daemon mid-turn; export; and Settings probes. For Codex, request a native file-change operation and deny it; record `grantRoot` decline if reachable, otherwise explicitly record that it was not exercised. MCP `env_vars` needs a live adapter/server check with a dummy value; the M1 app’s empty MCP list cannot establish forwarding.

The two absent reported-only performance rows need a committed measurement procedure or a driver disposition; an existing benchmark command cannot currently close them.