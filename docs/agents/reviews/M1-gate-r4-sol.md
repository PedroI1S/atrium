<!-- Reviewer: GPT-6.1 Sol via Codex (D-235, standing in for Neon/Argon), read-only. M1 gate round 4, dev @ 3717566. 2026-12-10. -->

# M1 gate review, round 4: security (Codex Sol)

## Verdict

**Pass with conditions.** On `3717566`, source inspection supports closing all ten new Neon round 3 findings. I found no new credential Allow, outside-workspace deletion Allow, daemon impersonation regression, or lost HardDeny in the inspected changes. This is conditional on Pedro’s current-snapshot macOS verification, live-provider checks and decision confirmations; it is not milestone sign-off. D-218–D-239’s settled limits remain accepted, including D-224’s program-specific rules and D-237’s gated-call threat model.

## Round 3 findings

“Fixed” means supported by source inspection and the cited regression coverage, using supplied execution results. I ran no tests.

Repository-relative abbreviations:

- `P`: `crates/atrium-core/src/policy`
- `T`: `crates/atrium-core/tests`
- `A`: `crates/atrium-agents/src`
- `D`: `crates/atrium-daemon/src`

### Neon’s ten new findings

| Finding | Status, implementation and test |
|---|---|
| **1 — Patch-derived writes/deletes** | **Fixed.** `P/tools.rs:4652` marks data-driven git writers Derived; `P/v4/tools/trees.rs:105` applies patch-derived handling. Tests: `T/m1_gate_r3_tools.rs:284`, `:316`, `:350`. |
| **2 — Copy-derived destinations and relative link targets** | **Fixed.** `P/v4/paths/command.rs:1962` checks directory-derived destinations and symbolic targets relative to the link’s folder; `P/v4/evaluate/dev/words.rs:1076` supplies best-effort derived checks. Tests: `T/m1_gate_r3_tools.rs:377`, `:443`, `:522`, `:936`. |
| **3 — Recursive `git grep`** | **Fixed.** `P/v4/tools/trees.rs:539` classifies roots and preserves implicit-cwd checking, including initial `--`. Tests: `T/m1_gate_r3_tools.rs:544`, `:566`, `:901`. |
| **4 — MCP `file:` URIs and HOME forms** | **Fixed.** `P/v4/evaluate.rs:4058` derives decoded paths, expands HOME forms and applies D-236’s scheme policy; derived paths receive ReadWrite checks. Tests: `T/m1_gate_r3_mcp.rs:252`, `:368`, `:427`, `:596`, `:634`. |
| **5 — Git log/show external drivers** | **Fixed.** Closed lists exclude the driver options; `P/v4/tools/trees.rs:432` additionally guards configured-command format selection. Tests: `T/m1_gate_r3_tools.rs:616`, `:1013`. |
| **6 — Separate-word device outputs** | **Fixed.** `P/tools.rs:3660`, `:3716`, `:4550` model output paths; the shared option reading feeds writer/device checks. Tests: `T/m1_gate_r3_tools.rs:642`, `:677`. |
| **7 — Optional push-option arity loses HardDeny** | **Fixed.** `P/tools.rs:4067` uses the optional-unread representation; shared reading retains both interpretations for force-push detection. Test: `T/m1_gate_r3_tools.rs:711`. |
| **8 — System unit-path listings break ordinary writes** | **Fixed under D-234/D-237/D-239.** `D/lib.rs:864` establishes prefixes; `P/gate.rs:425` adds them after discovery without listing their ancestors. Tests: `crates/atrium-daemon/tests/protected_service_files.rs:851`, `:1313`, `:1461`, plus traversal/configuration-link regressions at `:1030`, `:1071`, `:1114`, `:1166`, `:1204`. |
| **9 — Codex array command quoting/type loss** | **Fixed.** `A/codex/tools.rs:223` quotes every string element and rejects empty/mixed arrays. Tests at `:423`, `:449`; real-SessionGate adapter regression: `crates/atrium-agents/tests/codex_policy_e2e.rs:568`. |
| **10 — Incorrect MCP access-mode wording** | **Fixed.** `docs/agents/status.md:83` now says “checked for read and write.” Documentation inspection; implementation regression: `T/m1_gate_r2_rules.rs:264`. |

### Findings carried forward by both round 3 reviews

Astra reported **no new findings**. Its carried assessments, and Neon’s corresponding carry-overs, retain these dispositions.

| Finding | Round 4 status and evidence |
|---|---|
| **Astra R2 #1 — Always demo redirect** | **Fixed.** `docs/demos/M1-demo.md:34` uses `touch`; documentation inspection. Live repetition remains Pedro’s. |
| **Neon R2 #1 — Recursive git diff** | **Fixed.** `P/v4/tools/trees.rs:271`; tests `T/m1_gate_r2_tools.rs:267`, `:287`, `:306`. |
| **Neon R2 #2 — Attached path options** | **Fixed.** `P/v4/evaluate.rs:1819` retains shared option/path extraction; tests `T/m1_gate_r2_tools.rs:334`, `:355`, `:390`, `:421`. |
| **Neon R2 #3 — Base directories/tree readers** | **Fixed under D-230/D-231.** `P/v4/tools/trees.rs:105`, `:271`; tests `T/m1_gate_r2_tools.rs:443`, `:485`, `:510`, `:557`. |
| **Neon R2 #4 — MCP access mode/whitespace** | **Fixed.** `P/v4/evaluate.rs:4257` preserves derived ReadWrite resolution; tests `T/m1_gate_r2_rules.rs:264`, `:315`. |
| **Neon R2 #5 — Directory-change Allow hides Deny** | **Fixed.** `P/v4/evaluate.rs:933` excludes Allow coverage while retaining Deny evaluation; test `T/m1_gate_r2_rules.rs:470`. |
| **Neon R2 #6 — Push `--repo`** | **Fixed.** Shared push reading remains in `P/v4/evaluate/dev/deny.rs:2710`; test `T/m1_gate_r2_tools.rs:586`. |
| **Neon R2 #7 — Wrapper prefix rules** | **Fixed.** `P/v4/rules.rs:125`; tests `T/m1_gate_r2_rules.rs:614`, `:740`, and rule-form fixtures. |
| **Neon R2 #8 — Fetch file URLs** | **Fixed.** `P/v4/evaluate.rs:3340`; tests `T/m1_gate_r2_rules.rs:373`, `:411`, `:442`. |
| **Neon R2 #9 — Systemd search locations** | **Fixed under the subsequent decisions.** `D/lib.rs:864`, `:968`; daemon tests at `protected_service_files.rs:525`, `:645`, `:1431`. |
| **Neon R2 #10 — Codex settings inspection** | **Fixed.** `A/codex/settings.rs:244`, `:508`, `:577`; tests at `:1435`, `:1459`, `:1487`, `:1508`. |
| **Neon R2 #11 — Security wording** | **Fixed.** `app/src/ui/Security.tsx:42`; rendering regression `app/src/ui/security.test.ts:130`. |
| **B1 — Quoted tilde provenance** | **Fixed.** `P/model.rs:250`, `P/v4/lex.rs:1208`; tests `T/m1_gate_bypasses.rs:210`, `:226`, `:280`. |
| **B2 — Key/value path aliases** | **Fixed.** `P/v4/evaluate.rs:1819`; tests `T/m1_gate_bypasses.rs:338`, `:358`, `:374`. |
| **B3 — Conditional/failing directory changes** | **Fixed under the amended promise.** `P/v4/evaluate.rs:933`; tests `T/m1_gate_bypasses.rs:502`, `:521`, `:571`, and the lower-Deny regression above. |
| **M1 — Service/app protection** | **Fixed.** `D/lib.rs:824`, `:864`, `:968`; `protected_service_files.rs` covers default, discovered, linked and missing paths. |
| **M2 — Codex hook inspection** | **Fixed.** `A/codex/settings.rs:81` and adapter turn-boundary refresh at `A/codex/adapter.rs:2224`; settings/adapter suites. |
| **M3 — MCP arguments on argv** | **Deferred by decision D-229.** Residual arguments remain at `A/codex/adapter.rs:494`; M1 supplies an empty MCP list at `D/sessions.rs:359`. Must close before configurable servers become reachable. |
| **M4 — Compiled release identity** | **Deferred by decision D-200/D-202 to M8.** Release refusal remains intentional; development identity is not packaged release identity. |
| **M5 — Real-provider app walkthrough** | **Pedro-run item.** Execute `docs/demos/M1-demo.md` with Claude Code and Codex on the gate snapshot. |
| **M6 — Performance evidence** | **Partially.** Earlier accepted evidence remains; current macOS verification and the two missing reported measurements remain Pedro’s under D-229. |
| **m1 — Aggregate input bounds** | **Fixed.** `P/gate.rs:334`; tests `T/m1_gate_bypasses.rs:595`, `:626`. |
| **m2 — Claude local/managed settings** | **Fixed.** `A/claude/settings.rs:111`, `:223`; tests at `:905`, `:960`. |
| **m3 — Temporary MCP directory reuse** | **Fixed.** `A/claude/adapter.rs:2105`; regression `a_folder_already_at_the_chosen_path_is_never_reused` at `:3044`. |
| **m4 — Approval/question cross-resolution** | **Fixed.** `P/ledger.rs:238`; tests `T/ledger.rs:899`, `:922`, and daemon session coverage. |
| **m5 — Unbounded refusal tasks** | **Fixed.** `D/server.rs:75`, `:130`; socket regressions at `crates/atrium-daemon/tests/socket.rs:249`, `:285`. |
| **m6 — Missing security disclosures** | **Fixed.** `app/src/ui/Security.tsx:175`; `security.test.ts:99`. Current wording distinguishes interception, policy and isolation. |
| **m7 — Unsafe outside host** | **Fixed at M1 call sites.** `crates/atrium-host/src/process.rs:14`, `:55`; existing startup/upgrade caller tests. |
| **m8 — Synthetic provider identity** | **Fixed.** `crates/atrium-core/src/history/export.rs:983`, `app/src/ui/ThreadCard.tsx:24`; test `T/history.rs:1671`. |
| **m9 — Discarded startup diagnostics** | **Fixed.** `A/claude/normalizer.rs:1317`; startup-error regressions and golden fixture cited by round 3 remain applicable. |
| **m10 — X1/X3 closure claims** | **Pedro-run item.** Final-code native file-change denial, reachable grantRoot decline and MCP environment forwarding remain live evidence gaps. |
| **m11 — Current GUI recovery runs** | **Pedro-run item.** Current macOS `live_check.py` and `chat_check.py`; Linux rerun waiver remains D-200. |
| **m12 — KDE tray verification** | **Deferred by decision D-200** to the M2 stage 1 gate. |
| **m13 — Benchmark validity** | **Fixed.** `app/scripts/stream_bench.py:48`, `startup_bench.py:71`; corresponding `test_stream_bench.py` and `test_startup_bench.py` regressions. |
| **m14 — Stale must-fix rows** | **Fixed for the reported rows.** `docs/agents/m1-must-fix.md:86`, `:145`, `:193`, `:224`; documentation inspection. |
| **m15 — Flaky-test ownership** | **Fixed as an ownership finding.** N22 assigns orchestration ownership at `docs/agents/m1-must-fix.md:31`; timing sensitivity remains. |
| **m16 — Missing change records** | **Fixed.** CR-23–CR-25 start at `docs/agents/change-requests.md:285`; documentation inspection. |
| **m17 — M0 spike cleanup** | **Not fixed.** Still a gate-commit action under D-200, reiterated in `docs/agents/m1-gate-for-pedro.md:66`; preserve M2S1 evidence. |
| **n1 — Codex policy wording** | **Fixed.** `PLAN.md:162`; implementation uses `untrusted` outside FullAccess at `A/codex/adapter.rs:368`. Documentation/source inspection. |
| **n2 — Memory units** | **Fixed.** Earlier benchmark/report corrections remain applicable; no related changes in this round. |
| **n3 — Doctor worktree hook check** | **Fixed.** `scripts/doctor:103`; documentation/source inspection only. |

## Findings

No new findings.

The service-manager controls’ **Allow under a rule naming that program** follows D-224/D-238; it is not a bypass finding. Likewise, unknown programs’ implicit effects and repository configuration remain outside the stated promise. Security’s existing “Allowed code isn’t contained” disclosure covers that limitation; I found no additional disclosure gap requiring rework.

## Evidence

- Reviewed the brief, both round 3 reviews, D-218–D-239, M1-62/63/64 status rows, their cited review rounds, and both M1 contracts.
- Inspected `git log e4df8b6..HEAD`, the change statistics and security-relevant merged code: closed option/subcommand lists, copy/link derivation, recursive git reads, MCP URI decoding, systemd discovery and prefix protection.
- Traced production wiring through `D/sessions.rs:296` and `P/gate.rs:425`. Prefixes and discovery gaps reach session checks and approval re-evaluation. Ledger binding and one-use redemption remain at `P/ledger.rs:288` and `:299`; regression coverage includes `T/ledger.rs:260`, `:276`, `:744`, `:840`.
- Inspected daemon role/peer checks, Codex permission-policy selection, settings inspection, and export/snapshot creation. Private, exclusive creation remains in `crates/atrium-core/src/history/file.rs:20` and `crates/atrium-core/src/store/snapshot.rs:86`. No M1 route into an M2 stub was identified in the changed wiring.
- Relied on supplied Linux/Rust 1.99.1 verification: **1594 passed, 0 failed, 201 ignored M2S1 stubs**; fmt, clippy, protocol TS check, vitest **384 passed + 41 todo**, and application build. macOS remains unverified since 2026-12-02.
- Stand-in assignment follows D-198/D-235. M1-62/63 were authored by Opus 5.5 and M1-64 by Sonnet 5.5. Earlier Codex Sol task reviews are supporting evidence, not substitutes for inspecting this merged snapshot.
- No files were modified, created or deleted. No builds, tests, providers or custom reproducers were run.