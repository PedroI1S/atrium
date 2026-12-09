<!-- Reviewer: GPT-6 Astra via Codex, read-only. M1 gate round 3, dev @ e4df8b6. 2026-12-09. -->

# M1 gate review, round 3: Astra

## Verdict

**Pass with conditions.** On `e4df8b6`, source inspection and the supplied verification support closing Astra’s one new round 2 finding and Neon’s eleven. I found no new architecture defect, unauthorized wire change, or M1 route into an M2 panic stub. This is not sign-off: current-snapshot macOS verification, the real-provider app walkthrough and outstanding provider checks, two missing §14 measurements, gate-time M0 spike cleanup, and Pedro’s confirmations remain open. M3’s MCP argument exposure is **deferred by D-229**, not fixed; the M1 daemon still supplies no MCP servers.

## Round 2 findings

“Fixed” means supported by the cited implementation and regression tests, using the supplied execution results. I ran no tests.

Paths are repository-relative. In this section, `policy/` means `crates/atrium-core/src/policy/`.

| Finding | Status and evidence |
|---|---|
| **Astra 1 — Always demo uses a redirect** | **Fixed.** `docs/demos/M1-demo.md:34` now uses `touch /tmp/atrium-live-demo-always.txt`. Documentation inspection; the live repetition remains part of Pedro’s walkthrough. |
| **Neon 1 — recursive `git diff` reads** | **Fixed.** `policy/v4/tools/trees.rs:181` and `policy/v4/paths/recursive.rs:91` classify/check tree reads. Tests: `crates/atrium-core/tests/m1_gate_r2_tools.rs:267`, `:287`, `:306`, plus `r2_1` and `r3_4`. Home-root cases may Ask under the amended model; protected-root cases retain HardDeny. |
| **Neon 2 — attached short path options** | **Fixed.** `policy/v4/evaluate.rs:1750`, `:1823` use the shared option reader and resolve option values. Tests: `m1_gate_r2_tools.rs:334`, `:355`, `:390`, `:421`; subsequent device, glob and option-arity regressions remain present. |
| **Neon 3 — base directories and recursive archive/diff readers** | **Fixed under D-230/D-231.** `policy/v4/tools/trees.rs:113`, `:181`; `policy/v4/evaluate.rs:2775`. Tests: `m1_gate_r2_tools.rs:443`, `:485`, `:510`, `:557`, `:1588`, `:1611`. Unsupported/link-following options becoming non-rememberable Ask is intentional. |
| **Neon 4 — MCP read-only checking and whitespace paths** | **Fixed.** `policy/v4/evaluate.rs:3643` uses `AccessMode::ReadWrite`; `policy/v4/evaluate/dev/deny.rs:1063` uses the MCP write role. Candidate tiers include whitespace paths and bare names. Tests: `m1_gate_r2_rules.rs:264`, `:867`, `:964`, and D-232 regressions through `:1648`. |
| **Neon 5 — directory-change Allow hides lower Deny** | **Fixed.** `policy/v4/evaluate.rs:933` passes `AllowRules::None`; `policy/v4/rules.rs:924` skips Allow coverage while continuing Deny evaluation. Test: `m1_gate_r2_rules.rs:470`, with controls at `:547`. |
| **Neon 6 — `git push --repo=origin +main`** | **Fixed.** `policy/v4/evaluate/dev/deny.rs:2710` reads push options through the shared reader. Tests: `m1_gate_r2_tools.rs:586`, `:1202`, `:1702`. |
| **Neon 7 — bare/wrapped wrapper prefix rules** | **Fixed.** `policy/v4/rules.rs:125` validates the wrapped command; stored rules are revalidated at `:1033`. UI parity is in `app/src/chat/rule-form.ts:575`. Tests: `m1_gate_r2_rules.rs:614`, `:740`, shared validation fixtures and `rule-form.test.ts`. |
| **Neon 8 — incomplete `file:` URL interpretation** | **Fixed.** `policy/v4/evaluate.rs:3340`, `:3410`, `:3435` normalize URL readings and decode escapes; malformed values retain Unread. Tests: `m1_gate_r2_rules.rs:373`, `:411`, `:442`, `:787`, `:839`. |
| **Neon 9 — missing systemd locations** | **Fixed for the reported cases.** `crates/atrium-daemon/src/lib.rs:874` protects default, XDG and manager-reported unit locations; `crates/atrium-host/src/lifecycle.rs:580` queries the running manager. Tests: `protected_service_files.rs:427`, `:471`, `:646`, `:685`, `:705`; host query, timeout and decoding tests. |
| **Neon 10 — Codex plugin errors and duplicate/incomplete layers** | **Fixed.** `crates/atrium-agents/src/codex/settings.rs:244`, `:508`, `:577` deduplicate layers and fail closed on entry/read errors. Tests: `:1435`, `:1459`, `:1487`, `:1508`. |
| **Neon 11 — stale Security wording** | **Fixed.** `app/src/ui/Security.tsx:42` and `docs/contracts/m1-policy-rev4.md:263` describe the D-223/D-225 Ask floor. Rendering assertion: `app/src/ui/security.test.ts:130`. |

The older findings carried into round 2 retain these dispositions:

| Finding | Round 3 status |
|---|---|
| **B1 — quoted tilde provenance** | **Fixed.** `policy/model.rs:250`, `policy/v4/lex.rs:1208`; `m1_gate_bypasses.rs:210`, `:226`, `:280`. |
| **B2 — key/value path aliases** | **Fixed.** `policy/v4/evaluate.rs:1750`; `m1_gate_bypasses.rs:338`, `:358`, `:374`; attached forms additionally covered above. |
| **B3 — conditional/failing directory changes** | **Fixed under the amended promise.** `policy/v4/evaluate.rs:933`; B3 tests at `m1_gate_bypasses.rs:502` onward and `m1_57_follow_ups`; lower-ranked Deny regression now covered above. |
| **M1 — service/app protection** | **Fixed.** `crates/atrium-daemon/src/lib.rs:812`; `protected_service_files.rs`, including the new systemd cases above. |
| **M2 — Codex hook inspection** | **Fixed.** `codex/settings.rs:81`, adapter turn-boundary refresh; settings and `codex_adapter` suites, plus Neon 10’s regressions. |
| **M3 — MCP secrets in argv** | **Deferred by decision D-229.** Environment values are fixed; arguments still enter argv at `codex/adapter.rs:494`. M1’s empty list remains at `daemon/src/sessions.rs:355`. Resolve before enabling configurable Codex MCP servers. |
| **M4 — compiled release identity** | **Deferred by decision D-200/D-202 to M8.** Release refusal remains intentional; this is not a delivered release identity. |
| **M5 — real-provider app walkthrough** | **Pedro-run item.** Run the corrected `docs/demos/M1-demo.md` procedure with both providers, as specified below. |
| **M6 — performance evidence** | **Partially.** D-203 closes macOS pop-out evidence; D-200 accepts older Linux evidence. Current macOS runs and the two missing reported-only measurements remain Pedro’s under D-229. |
| **m1 — aggregate input bounds** | **Fixed.** `policy/gate.rs:188`; tests `m1_gate_bypasses.rs:595`, `:626`. |
| **m2 — Claude local/managed settings** | **Fixed.** `claude/settings.rs:111`, `:223`; tests at `:905`, `:960` and the MDM fixture. |
| **m3 — temporary MCP directory reuse** | **Fixed.** `claude/adapter.rs:2105`; `a_folder_already_at_the_chosen_path_is_never_reused`. |
| **m4 — approval/question cross-resolution** | **Fixed.** `policy/ledger.rs:238`; `core/tests/ledger.rs:922`, `daemon/tests/sessions.rs:355`. |
| **m5 — unbounded refusal tasks** | **Fixed.** `daemon/src/server.rs:75`, `:130`; `daemon/tests/socket.rs:249`, `:285`. |
| **m6 — missing security disclosures** | **Fixed.** `app/src/ui/Security.tsx:195`; `security.test.ts:99`. |
| **m7 — unsafe outside host** | **Fixed at M1 call sites.** `host/src/process.rs:14`, `:53`; daemon startup and upgrade callers. Existing binary/upgrade tests provide caller coverage. |
| **m8 — synthetic provider identity** | **Fixed.** `core/src/history/export.rs:983`, `app/src/ui/ThreadCard.tsx:24`; `history.rs:1671`, `sessions.rs:1409`. |
| **m9 — discarded startup diagnostics** | **Fixed.** `claude/normalizer.rs:1333`; normalizer startup-error tests and golden fixture. |
| **m10 — X1/X3 closure claims** | **Pedro-run item.** Native file-change denial, reachable `grantRoot` decline and MCP environment forwarding remain unproved live; exact cases below. |
| **m11 — current GUI recovery runs** | **Pedro-run item.** Run `live_check.py` and `chat_check.py` on macOS at the gate snapshot. Linux reruns remain waived by D-200. |
| **m12 — KDE tray verification** | **Deferred by decision D-200** to the M2 stage 1 gate. |
| **m13 — benchmark validity** | **Fixed.** `stream_bench.py:48`, `:62`; `startup_bench.py:71`, `:253`, `:455`; their Python test suites and M1-55 review. |
| **m14 — stale must-fix ownership/closure rows** | **Fixed for the reported rows.** `docs/agents/m1-must-fix.md:86`, `:145`, `:193`, `:224`; documentation evidence. |
| **m15 — flaky-test ownership** | **Fixed as an ownership finding.** N22 assigns remaining timing/reaping failures to orchestrator verification; `m1-must-fix.md:31`. Timing sensitivity remains. |
| **m16 — missing change records** | **Fixed.** CR-23–CR-25, `docs/agents/change-requests.md:285` onward. |
| **m17 — M0 spike cleanup** | **Not fixed yet.** Scheduled for the gate commit by D-200; preserve the separately authorized M2S1 spike/evidence. |
| **n1 — Codex policy wording** | **Fixed.** `PLAN.md:162` specifies `untrusted`; documentation inspection. |
| **n2 — memory units** | **Fixed.** Bench reports distinguish MiB/MB; script conversion tests remain applicable. |
| **n3 — doctor worktree hook check** | **Fixed.** `scripts/doctor:103` applies the prohibition only to the main checkout; inspected, not executed. |

## Findings

No new findings in the architecture, scope and gate review.

One evidence clarification: `docs/agents/status.md:83` says MCP paths “are read as reads.” The implementation and M1-60’s final review establish **read/write** checking. The closure assessment above uses the code and tests, not that sentence.

## Promise table

**Δ marks a changed verdict or qualification since Astra’s round 2 table.** A corrected implementation can retain “Delivered” while gaining stronger evidence; that alone is not a verdict change.

“Delivered” relies on supplied automated results and recorded checks. It does not imply current macOS or live-provider verification. Paths abbreviated below: `core/`, `daemon/`, `agents/`, `host/`, `client/`, `protocol/` mean their corresponding `crates/atrium-*` directories.

### PLAN M1 and UI coverage

| Promise | Code anchor | Test/check | Round 3 verdict |
|---|---|---|---|
| Cargo workspace; daemon owns sessions, store, policy | `Cargo.toml`; `daemon/src/lib.rs:982` | Workspace and daemon suites | Delivered |
| Protocol and generated TS | `protocol/src/lib.rs:35`; `bindings/protocol.ts` | Serde; `scripts/check-protocol-ts` | Delivered; v3 authorized by D-222 |
| SQLite store | `core/src/store/mod.rs:190` | `core/tests/store.rs` | Delivered |
| Detached start, single instance, crash reaping | `app/src-tauri/src/bridge.rs:287`; `daemon/src/upkeep.rs:41` | Lifecycle/recovery/binary suites | Delivered |
| Thin client and Tauri shell | `client/src/lib.rs:132`; `bridge.rs:219` | Client/bridge suites; demo | Delivered |
| Claude Code in shipped daemon | `daemon/src/main.rs:123`; `agents/src/claude/adapter.rs` | `binary_adapters`; Claude fixtures | Delivered; live app walkthrough untested |
| Codex app-server adapter | `agents/src/codex/adapter.rs:158` | Codex suites; M1-08L | Delivered; live app/X1/X3 incomplete |
| Home chat, streaming, Markdown, usage | `app/src/chat/transcript.ts:144`; `markdown.ts:363` | Vitest; demo 1–3 | Delivered with synthetic evidence; live untested |
| Approval queue, Allow/Deny/Always | `core/src/policy/gate.rs`; `app/src/chat/requests.ts` | Ledger/gate suites; demo 2 | **Δ Delivered; checklist corrected, live run pending** |
| Question answer/decline | `core/src/policy/ledger.rs:238`; `requests.ts` | Question/withdraw suites; demo 3 | Delivered; live Claude continuation untested |
| Thread state machine | `core/src/attention/mod.rs:47` | Attention tables | Delivered |
| Inbox, ⌘J, ⌘⇧J | `app/src/chat/inbox.ts`; `app/src/ui/jump.ts` | Vitest; demo 4–5 | Delivered |
| Stop/end/resume/stale refusal | `daemon/src/sessions.rs` | Sessions/recovery; demo 7 | Delivered; live app resume untested |
| Rename/export/archive | `core/src/store/writer.rs:552`; `history/export.rs:75` | History/sessions; demo 9–10 | Delivered |
| Batch approvals | `app/src/chat/batch.ts` | Vitest; demo 11 | Delivered |
| Rule editor/list/invalid stored rules | `app/src/ui/RuleEditor.tsx`; `core/src/policy/v4/rules.rs:1033` | Rules, wrapper regressions, UI fixtures | Delivered |
| Security disclosures | `app/src/ui/Security.tsx:42`, `:195` | `security.test.ts`; demo 12b | Delivered; wording now matches D-223/D-225 |
| Enforcement details | `app/src/ui/EnforcementDetails.tsx` | Enforcement tests; demo 13 | Delivered |
| Native notifications/toggles | `core/src/attention/mod.rs:209`; daemon upkeep | Notification suites; demo 6 | Delivered |
| Keep running at login | `host/src/lifecycle.rs`; `daemon/src/lib.rs:874` | Lifecycle/protected-service suites | Delivered; expanded Linux protection |
| Tray/menu bar | `app/src-tauri/src/lib.rs:748` | Prior macOS manual evidence | Delivered on macOS; Linux run deferred D-200 |
| Forced-close/crash/draft recovery | Client state, app persistence, store WAL | `live_check.py`; `chat_check.py` | Delivered; current macOS rerun pending |
| Missing/expired login failure state | `agents/src/claude/normalizer.rs:1333` | Startup-error golden/tests | Delivered for supplied diagnostics; live check pending |
| Native IDs per incarnation | `core/schema/0001_init.sql`; session writer | Store/history/session suites | Delivered |
| Markdown/JSONL and daily snapshots | `core/src/history/export.rs:75`; `daemon/src/upkeep.rs:190` | History/store/demo | Delivered |
| Performance | Committed benches; daemon perf example | Platform table below | Partial |
| Later heavy features | PLAN milestones; M2 declarations | Diff/call-site inspection | Out of M1 |

### M1 contract §§2–13

Related clauses retain round 2’s grouping where the same mechanism proves them.

| Obligation | Code anchor | Test/check | Verdict |
|---|---|---|---|
| §2: no dependence on spike crates | Workspace/crate manifests | Build evidence; unchanged dependency graph | Delivered |
| §2: delete M0 spikes at gate | `spikes/`; D-200 | Source inventory | Missing until gate cleanup |
| §2: no remaining M1 stubs | Stub/ignore inventory | Source scan | Delivered; M2 excluded by D-222 |
| §2: unsafe confinement, D-061 exception | `host/src/process.rs:14`; `host/src/lifecycle.rs:705` | Source inspection; caller/host tests | Delivered at M1 call sites |
| §2: ownership/dependency boundaries | Crate manifests; core API | Diff and prior audit | Delivered |
| §3: per-session probes/descriptors/changes | Codex refresh; Claude refresh | Adapter/probe suites | Delivered |
| §3: Full requires complete known coverage/configuration | Protocol enforcement types; adapters | Enforcement/settings suites | Delivered |
| §3: unreadable/unknown settings downgrade | `agents/src/codex/settings.rs:508`, `:577`; Claude settings | New error/layer tests | Delivered |
| §3: coverage, policy, isolation distinct | `EnforcementDetails.tsx`; `Security.tsx` | UI tests | Delivered |
| §4: fixed role; verified App; failed identity refused | `daemon/src/server.rs:145` onward | Socket/peer/adversarial suites | Delivered for supported dev/perf operation |
| §4: compiled release identity | `daemon/src/main.rs:117` | Refusal behavior; D-200/D-202 | Out of M1 until M8 |
| §4: Dev gated; Agent refused; authority enforced | Server; protocol command authority | Socket/adversarial suites | Delivered |
| §4: same-user/no-isolation disclosure | `Security.tsx:185` | Rendering test | Delivered |
| §5: ledger alone owns request status | `core/src/policy/ledger.rs`; store requests | Ledger/store suites | Delivered |
| §5: pending cap, exact binding, one-use redemption | Gate/ledger | Ledger/adversarial suites | Delivered |
| §5: expiry and stale-incarnation refusal | `daemon/src/upkeep.rs:41`; ledger | Recovery/withdraw/ledger suites | Delivered |
| §5: remember atomically; never revive expired requests | `ledger.rs:199` | Ledger atomicity/expiry tests | Delivered |
| §5: remember only eligible literal calls | `core/src/policy/v4/rules.rs`; `docs/demos/M1-demo.md:34` | Rules/ledger; corrected procedure | **Δ Delivered; demo inconsistency removed** |
| §5: redemption rechecks policy and paths | `core/src/policy/gate.rs` | Ledger/adversarial tests | Delivered |
| §5: question/approval type isolation | `ledger.rs:238` | Ledger and session regression tests | Delivered |
| §6.1: incarnations, ordered normalized events, user messages | Agent protocol; adapter normalizers; writer | Golden/consistency/store suites | Delivered |
| §6.1: inline/delta limits and verified reconstruction | History export; transcript | History/transcript suites | Delivered |
| §6.1: bounded output/diagnostics/raw records; separate context/usage | Protocol limits; normalizers | Fixture/normalizer suites | Delivered |
| §6.2: framed versioned protocol; mismatch refusal | `protocol/src/lib.rs:35`; codecs | Protocol/socket suites | Delivered; authorized v3 |
| §6.2: control priority, queue bounds, local lag | Daemon connection/hub; client state | Backpressure/replay suites | Delivered |
| §6.2: replacement subscriptions/cursor validation | Server subscription paths | `daemon/tests/socket.rs:351`, `:500` | Delivered |
| §6.2: daemon owns MCP list/resume configuration | `daemon/src/sessions.rs:355` | Session suites | Delivered; M1 list empty |
| §6: public/wire changes authorized | Diff; D-229–D-232 | Contract/decision comparison | Delivered; no uncovered wire change |
| §7: WAL, one writer, bounded readers, atomic projections | `store/mod.rs:190`; `writer.rs:392` | Store suites | Delivered |
| §7: storage-full refusal, cleanup, recovery | Store writer; `upkeep.rs:147` | Disk-full suites | Delivered |
| §7: transactional migrations; startup failure | `store/migrate.rs:15`, `:40` | Rollback tests | Delivered; only 0001 registered |
| §7: daily idle snapshots, 0600, seven retained | `store/snapshot.rs:46`; `upkeep.rs:190` | Snapshot/store suites | Delivered |
| §8: pure transitions, sticky terminals, unverified cleanup | `attention/mod.rs:47` | Attention/recovery suites | Delivered |
| §8: ranking, oldest attention, assistant-only unread | `attention/mod.rs:172`; projections | Attention/store suites | Delivered |
| §8: grouped/throttled/focus-aware/configurable notifications | `attention/mod.rs:209`; daemon upkeep | Notification suites/demo | Delivered |
| §9/D-050: data unreadable; config/service/app unwritable | `daemon/src/lib.rs:812`, `:874`; MCP read/write checking | Protected-service and MCP regressions | Delivered; round 2 holes closed |
| §10: lock before stale socket removal; detached start/private logs | Host lifecycle; bridge | Lifecycle/start-refusal suites | Delivered |
| §10: verified graceful/forced replacement | `app/src-tauri/src/upgrade.rs` | Upgrade suites | Delivered; current macOS check pending |
| §10: groups, verified cleanup, bounded termination | Host supervision; query group guard | Supervision/query timeout suites | Delivered; documented macOS fixture limitation |
| §10: closing events survive backpressure | Adapter terminal tails | Saturation/withdraw suites | Delivered |
| §11: one client, bounded window queues/resync | `client/src/state.rs:155`; `bridge.rs:219` | Client/bridge suites | Delivered |
| §11: invoke commands; windows cannot stall others | Bridge commands; client state | Client/bridge suites | Delivered |
| §11: forced-close/crash/draft recovery | App persistence; daemon recovery | GUI scripts | Delivered; current macOS rerun pending |
| §11: bounded transcript and paging | `app/src/chat/transcript.ts:144` | Transcript tests; streaming report | Delivered |
| §11.1: runtime tokens/native alpha/accessibility/Linux opacity | Theme/window modules; macOS integration | Theme/window tests; prior GUI checks | Delivered |
| §12: no model HTML injection | `app/src/chat/markdown.ts:363`; renderer | Markdown security tests | Delivered |
| §12: permitted links; resolved in-folder reveal | `app/src-tauri/src/links.rs:26`, `:79` | Scheme/symlink tests | Delivered |
| §12: bounded raster images; no inline SVG; remote opt-in | Markdown/image renderer | Security tests | Delivered |
| §12: fixed CSP/capabilities; no agent-selected authority | `app/src-tauri/tauri.conf.json:17`; capabilities | Configuration/content checks | Delivered |
| §13: native IDs; damaged messages marked, never patched | `core/src/history/export.rs:75` | History suites | Delivered |
| §13: exclusive 0600 export, redaction, safe Debug | History file/redactor; adapter types | History/Debug suites; D-199 | Delivered within disclosed redaction limit |
| §13: synthetic session identity | `history/export.rs:983` | History/session regressions | Delivered |
| M1 behavior survives M2 declarations | `daemon/src/commands.rs:225`, `:679`; `sessions.rs:310` | Routing/scope/migration inspection | Delivered; workspace functionality dormant |

### Policy rev 4

| Obligation | Code/test evidence | Verdict |
|---|---|---|
| §1: TooLarge → HardDeny → winning Deny → hard-link Ask → exhaustion → authorization | `core/src/policy/v4/evaluate.rs:89`; section-10/evaluator suites | Delivered |
| §1: retain hits through doubt/exhaustion; never invent hits | Outcome accumulation; budget/adversarial suites | Delivered within recorded model/exceptions |
| §2/D-218–219: directory changes ask, cannot be remembered or covered | `evaluate.rs:933`; `rules.rs:924`; `m1_gate_r2_rules.rs:470` | Delivered; lower-ranked Deny hole now closed |
| §2/D-223–225: uncovered Unread asks for every subject | Decision procedure; rules; follow-up suites | Delivered |
| §2/D-224: naming rule covers only Unread(program) | `evaluate.rs:296`; program-pinning suites | Delivered |
| §2: best-effort checks only add protection; stated assumptions remain | Evaluator/dev pass; Security text | Delivered |
| §§3–4: provenance, closed syntax/wrappers, bounded nesting | Lexer/model/units; wrapper validator | Delivered |
| §5: literal resolution, identities, aliases, deepest ancestor, uncertainty | Path resolver/sensitive checks; P2 suites | Delivered |
| §5: exact/variant globs; selectors distinct from filters | Glob/command paths; section-10/P2 suites | Delivered |
| §5: recursive roots, links, bounded hard-link exception | `paths/recursive.rs:91`; tree-reader regressions | Delivered within stated exceptions |
| §5: uncertain cwd retains last-known checks | Command paths; B3/follow-up suites | Delivered |
| §5: earlier/concurrent writers and derived destinations are Unread | Tool effects/P2; section-10 rows 18/21/22 | Delivered |
| §6: tool roles/options/pinning/Home guards | Shared `tools/options.rs`; `tools/trees.rs`; `m1_gate_r2_tools` | Delivered under D-230/D-231 |
| §7: scope precedence, best-effort Deny, no plain-Unread coverage | `rules.rs:700`, `:924`; lower-Deny regressions | Delivered |
| §7: reject invalid prefixes; stored invalid rules inert | `rules.rs:125`, `:1033`; wrapper tests/UI fixtures | Delivered |
| §7: canonical path scopes; eligible exact remember only | Rule evaluator/remember matcher; ledger suites | Delivered |
| §8: byte/structure/compute/allocation/filesystem caps; retained Deny | Gate/evaluator budgets; old and new adversarial suites | Delivered for reviewed changes |
| §9: Unread/Exhausted notice, no Always | Evaluator/request UI/ledger | Delivered |
| §9: accurate assumptions and hard-deny scope text | `Security.tsx:42`; `security.test.ts:130` | Delivered; round 2 wording corrected |
| §13: examples and independent boundaries | Section-10, properties and adversarial suites | Delivered using supplied Linux verification |

### §14 performance

No performance verdict changed since round 2. D-200 accepts older Linux evidence; it does not supply absent measurements.

| Row | macOS evidence | Linux evidence | Verdict |
|---|---|---|---|
| TTI, 30 warm launches | Dec 3: median **363 ms**, p90 **387 ms**; spawn→TTI 371 ms | Older evidence; no qualifying D-111 measurement established by round 2 | macOS historical pass; Linux exception D-200 |
| Idle app memory | Dec 3: worst launch median **97.2 MB**; 188.4 MB spike for 2 s | Older **151.4–152.5 MiB** private PSS | Historical pass; Linux rerun waived |
| Streaming | Dec 3: p99 **18 ms**, long-frame share **0–0.056%** | Older p99 **21–22 ms**, **0.2–0.4%** long frames | Historical pass under whole-ms rAF reading |
| Streaming memory | Dec 2 WebContent **520–538 MiB**; Dec 3 app+webviews **646.0–712.6 MiB** | Earlier reports | Reported; aggregates differ |
| Pop-out cost | Dec 3: **+36.7 MiB**, five launches | Older **+71.2 MiB** | Reported; D-203 closed missing macOS evidence |
| Reconnect p95 | Dec 2: **6.53 ms** | Older **3.2–3.8 ms** | Historical pass |
| Daemon idle | Dec 2: **20.8 MiB** | Older **18.4–18.6 MiB** | Historical pass |
| Replay 100k | Dec 2: **191–198 ms** | No current evidence established | macOS reported; Linux rerun waived |
| Synthetic keystroke→paint p95 | Absent | Absent | Missing; Pedro gate item D-229 |
| First launch after reboot | Absent | Absent | Missing; Pedro gate item D-229 |

## For Pedro at the gate

1. **Verify the final gate snapshot on macOS.** The last complete macOS verification is December 2, before this rework. Run these separately, using the project’s single-build discipline:

   ```text
   scripts/doctor
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   scripts/check-protocol-ts
   cargo test --workspace --no-fail-fast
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

2. **Complete the real-provider app walkthrough for Claude Code and Codex.** Follow `docs/demos/M1-demo.md` in isolated test data. Include streaming, Allow once, Deny, questions where supported, stop/end/resume, daemon recovery, export and provider probes. For Always, send exactly:

   ```text
   Run exactly: touch /tmp/atrium-live-demo-always.txt
   ```

   Select **Always in Home**, repeat the same request, and verify the stored exact rule and absence of another Atrium approval.

3. **Close the remaining live-provider evidence precisely.**
   - Codex: request a **native file-change operation**, deny it, and verify the file remains unchanged. A denied shell write does not exercise this path.
   - Exercise `grantRoot` decline if the provider emits it; otherwise record it as **not exercised**, not passed.
   - Verify MCP `env_vars` forwarding through the real adapter/server with a dummy value such as `ATRIUM_MCP_PROBE=atrium-m1-r3-canary`; the server should report receiving that value, while it must not appear in the provider command line. The existing empty M1 MCP list cannot prove forwarding. A dedicated live fixture is still needed; I did not find an existing command that establishes this assertion.
   - Preserve D-190’s actual coverage limits: Fetch/Subagent not intercepted and hooks Unknown unless new evidence establishes otherwise.

4. **Supply or explicitly dispose of the two absent reported-only §14 measurements.** First launch after reboot and synthetic keystroke→paint p95 still lack a committed procedure/result. The existing benchmark commands above do not establish the latter. Record the procedure and input with the measurements, or a gate exception.

5. **Confirm D-218 through D-232**, especially:
   - conservative directory-change detection and its accepted extra asks;
   - every-subject Unread Ask floor and the narrowly scoped D-224 program-rule exception;
   - D-229’s unreachable-in-M1 MCP argument residual;
   - D-230/D-231’s closed portable/inert option lists and ordinary commands that now ask;
   - D-232’s normalized lexical limits and accepted long-name filesystem risk.

   D-226 does not delegate Pedro’s security-default confirmations or milestone sign-off. M2 contract approval/freeze remains separate.

6. **Finish gate administration.** Remove only the M0 spike sources scheduled for deletion, preserve M2S1 evidence, incorporate both round 3 reviews, record any remaining exceptions, and explicitly sign off before moving `main`. D-199’s completed save-panel check need not be reopened merely because it appears in an older checklist. KDE tray verification remains assigned to the M2 stage 1 gate.

## Notes for M2

- **No architectural reversal is required by the inspected M1 changes.** Daemon ownership, the single client, ledger authority and normalized event history remain suitable foundations.
- **0002 remains dormant:** `core/src/store/migrate.rs:15` registers only 0001. M2 workspace commands return `not_implemented`; startup recovery’s M2 placeholder returns `Ok(())`.
- **Workspace policy remains closed to M1:** creation and remembering are rejected at `daemon/src/commands.rs:225`, `:679`; stored workspace scopes do not match at `core/src/policy/v4/rules.rs:1000`. Home passes no workspace ID, folder or git directories.
- Enable M2 migrations, routing, process ownership and stream handling together with their tests. Do not weaken M1 recovery or approval expiration while adding multi-owner processes.
- Keep the shared option reader authoritative. New tools/options must not recreate independent policy parsers.
- Measure the accepted additional approval traffic in M2S1-16. Ordinary commands excluded by D-231 are not defects to “fix” by silently relaxing coverage.
- Resolve D-229 before configurable Codex MCP servers become reachable.
- Core→agents coupling and the coexistence of precise and best-effort policy readings remain maintenance concerns, not newly established M1 defects.

## Evidence

**Read-only review.** No files were modified, created or deleted. No build, test, benchmark, provider, app or doctor command was run.

**Snapshot and execution evidence relied upon:** `e4df8b6`; supplied Linux Rust 1.99.1 verification: **1,530 passed, 0 failed, 201 ignored**, fmt, clippy, protocol TS check, Vitest **384 passed + 41 TODO**, and build. `git log` and `git diff` establish **61 changed files, 12,067 insertions and 266 deletions** since `4d4783f`.

**Documents and prior checks:** the gate brief; both round 2 reviews; D-218–D-232; task status/handoffs; M1-59 round 5, M1-60 round 8 and M1-61 round 6 approvals; both M1 contracts; PLAN M1/gate scope; must-fix ownership; December 2 macOS verification; December 3 benchmarks; M1-08L and its remaining live limitations.

**Direct code checks:** shared option reading and tree effects; path-valued options; force-push parsing; directory-change rule precedence; wrapper validation; Fetch normalization; MCP read/write roles, candidate tiers and D-232 normalization; systemd path discovery/decoding/process cleanup; Codex settings failure handling; corrected demo; migration registration; dormant workspace routing/scopes; ignore inventory and doctor preflight. Unchanged M1 areas retain round 2 evidence rather than being represented as newly executed checks.

**Ignored/skipped tests:**

| Group | Count | Reason/owner |
|---|---:|---|
| Git | 40 | M2S1-02 stubs |
| Checks | 22 | M2S1-03 stubs |
| Host PTY/supervision | 8 | M2S1-04 stubs |
| Core store | 19 | M2S1-05 stubs |
| Core policy | 4 | M2S1-06 stubs |
| Daemon workspace/worktree/git/session/check/recovery | 43 | M2S1-07a stubs |
| Daemon streams/terminals | 19 | M2S1-07b stubs |
| Attention | 3 | M2S1-08 stubs |
| Host peer/client/Tauri bridge | 23 | M2S1-09 stubs |
| Protocol | 4 | M2S1-13a stubs |
| Adversarial | 16 | M2S1-13b stubs |
| **Linux total** | **201** | Authorized M2 contract scaffolding |
| Additional non-Linux conditional ignore | **1** | `host/tests/adversarial_supervise.rs:381`: Python re-exec prevents the intended leader-identity fixture |

The **41 Vitest TODOs** remain workspace views 11, changes 8, checks 7, terminal 10 and terminal adversarial 5, assigned to M2 tasks. No skipped M1 Vitest test was found. Permission-dependent branches can skip assertions under privileged execution; the real-systemctl integration check can return without exercising a manager when none is available. Those are separate from the ignored-test count.

N16–N19 retain recorded fixes; N19 has substantial prior macOS repetition evidence. N21’s increased bound is D-192/M1-50. N22 leaves remaining timing/reaping failures with the orchestrator’s verification task, which must report machine load. M1-61 additionally records the hermetic daemon-test runner and the host fixture’s `ETXTBSY` retry. `scripts/doctor` still contains the D-030 location, connectivity and conflict-copy preflight, plus the corrected main-checkout hook condition.