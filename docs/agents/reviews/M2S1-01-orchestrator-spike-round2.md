<!-- Reviewer: GPT-6.1 Sol via codex exec, read-only. Round 2 = agent/opus/M2S1-01-orchestrator-spike aecccc2..7544ee9. 2026-12-08. -->

# M2S1-01 review, round 2 (Codex)

## Verdict

**request changes**. The recorded evidence supports the three experimental answers and the approval hang; the offline replay exactly reproduces committed `replay-r2.json`. Most round 1 corrections are complete. Two issues remain: the proposed program-rule exception contradicts D-223 and needs an explicit amendment, and the live acceptance check can pass without exercising a delayed approval.

## Findings

### 1. Major — Change 15 treats a D-223 exception as a clarification

- **Where:** `docs/spikes/M2S1-01-orchestrator.md:305`, verdict and L4–L6 forecasts.
- **Problem:** D-223 explicitly requires a non-rememberable Ask for **any Unread command line in every setting**. Naming Any and FullAccess as examples does not exempt program rules. Change 15 instead calls this unsettled and labels its owner “D (CR if ‘no’)”, although **allowing** Unread through program rules would relax the new safety promise. Consequently, the advertised L4–L6 route to ≤20/h requires a contract amendment; it is not available under D-223 as written.
- **Fix:** Treat the current answer as “program rules cannot authorize Unread.” Label L4–L6 as conditional on an explicit CR amending D-223 and the affected contracts. Correct change 15’s ownership and the go prerequisites, or develop the alternative workflow through Checks under unchanged D-223.

### 2. Major — Delayed-approval acceptance can pass without testing the bug

- **Where:** `spikes/m2s1-orchestrator/src/bin/live.rs:563–597`; matching `acceptance()` in `export_evidence.py`.
- **Problem:** Acceptance checks redemption only for entries present in `late_answers`. If the model completes its worker calls before the parent turn ends, no approval is delayed. Both completion files can exist and the prescribed delay test exits 0 with `late_answers: 0`, without testing the failure. A delayed answer alone also does not establish that an intervening orchestrator turn completed while the worker approval remained pending.
- **Fix:** For the delayed regression scenario, require a worker approval requested after the initial parent turn, an intervening turn completion before its answer, successful redemption of that same request, and worker completion. Fail or report an inconclusive run when those conditions were not exercised. Mirror this requirement in the exporter and report.

## Checked and fine

- **Replay:** Reran the recorded sample with the cutoff and spike-transcript exclusion. All JSON fields exactly match committed `replay-r2.json`: 1,433 calls, S1 Trusted D-223 median **148.5 asks/h**, acceptance exit **1**. No-input, empty and missing-input cases return **2**. Minimum-sample checks explicitly suppress rates and return **3**.
- **Export:** Executed `export_evidence.py` with writes intercepted in memory. All seven generated files match the committed evidence; no files were created or modified.
- **Background completions:** Committed timelines support unsolicited idle-session completions and the next-message comparison. The approximately 20 ms claim applies to the measured background Bash completion; other latencies are separately reported.
- **Subagent gate:** Evidence supports the shared hook path, worker identifiers, 11 calls per setting and Ask totals **8 / 8 / 2**. Rev 4 Normal/Trusted stand-ins and derived S1 behavior are disclosed.
- **Rate method:** Five-minute capped timestamp gaps, merged thread activity, 30-minute orchestrator block boundaries and seven qualifying blocks are documented. These are activity estimates from one session, not general usage measurements. L0–L1 are measured; L2–L6 are explicitly assumptions. The large Unread remainder correctly invalidates the old FullAccess forecast.
- **Live bug:** The cancelled `req-3`, late `AlreadyResolved`, missing worker completion and shutdown trace convincingly demonstrate the hang. Adapter request clearing and daemon turn expiry are appropriate fix locations.
- **Change list:** Now 15 numbered items, with change 3 split into extraction and policy work. Change 3b identifies contract amendments, retained safety checks, preset behavior, implementation paths and tests. Other ownership assignments are reasonable, subject to finding 1. The median target and minimum sample are reasonable provisional usability criteria; the delayed regression needs finding 2’s enforcement.
- **Privacy and hygiene:** No prohibited private contents, credentials, emails, tokens or unexpected personal paths found in committed evidence or report. Synthetic probe commands are identifiable. No production code changed; the spike’s separate workspace keeps it outside root `cargo test --workspace`.
- Review remained read-only; no live Claude sessions were started.

## Round 1 findings

1. **Partially fixed** — Historical results labelled and D-223 replay added; program-rule exception still misclassified.
2. **Fixed** — Sanitized evidence committed and export reproduced exactly.
3. **Partially fixed** — Replay validation and sample minimum fixed; delayed live acceptance remains vacuous when the scenario is not exercised.
4. **Fixed** — Adapter extraction and policy CR separated, with checks, paths and tests specified.
5. **Fixed** — Nearest-rank p90 correctly described as the highest of seven blocks.