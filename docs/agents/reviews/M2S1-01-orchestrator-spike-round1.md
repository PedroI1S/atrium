<!-- Reviewer: GPT-6.1 Sol via codex exec, read-only. agent/opus/M2S1-01-orchestrator-spike @ aecccc2. 2026-12-08. -->

# M2S1-01 review, round 1 (Codex)

## Verdict

**request changes**. The local recordings support the background-completion behavior, subagent gate verdicts, and delayed-approval hang; the proposed adapter and daemon fix locations are sound. However, the evidence is absent from the commit, D-223 invalidates the optimistic FullAccess forecast, and the acceptance bar and change ownership need corrections.

## Findings

### 1. Major — D-223 invalidates the FullAccess friction forecast

- **Where:** `docs/spikes/M2S1-01-orchestrator.md:26`, change-list items 9 and 11; replay’s derived settings.
- **Problem:** The projected 18/h or 6/h depends on FullAccess allowing Unread. Under D-223, the 652 Unread calls remaining after stripping leading `cd` still ask in every setting. That is **71.4% of the 913 rewritten calls**. Together with the existing 47 non-D-218 Unread asks, these represent roughly **95 asks per active hour** across 7.39 hours, before remaining causes. This is an aggregate estimate, not a corrected median.
- **Fix:** Preserve the historical results as pre-D-223 measurements, add a D-223 estimate or derived replay column, and revise the forecast, workflow requirements, and preset decision. FullAccess alone no longer solves this friction.

### 2. Major — Recorded evidence does not travel with the report

- **Where:** `spikes/m2s1-orchestrator/`; report’s “Rerunning” section.
- **Problem:** No live summaries, recorded event fixtures, or replay output are committed. The cited recordings exist under `/home/rodrigo/.t-spike01/`, and I checked them, but another checkout cannot verify the three answers or hang reproduction from repository evidence.
- **Fix:** Commit sanitized timelines and gate/ledger summaries for the cited scenarios, plus aggregate replay output and input-selection metadata. Exclude raw transcripts, message contents, and complete real command lines.

### 3. Major — Acceptance can pass without a meaningful replay sample

- **Where:** Report change-list item 14; `spikes/m2s1-orchestrator/src/bin/replay.rs:356`, `:365`.
- **Problem:** Empty samples return median and p90 of zero. Blocks shorter than 15 active minutes are discarded, so a short fresh session—or unreadable input, silently treated as empty—can report **0 asks/h** and satisfy the proposed threshold.
- **Fix:** Require readable, nonempty inputs and a documented minimum sample covering representative orchestration and worker activity. Report insufficient samples as unavailable or failure. Keep the ≤20/h threshold as a driver-approved usability target, evaluated under D-223, and require the delayed worker approval specifically to redeem and produce its completion file.

### 4. Major — Item 3 needs an explicit contract disposition

- **Where:** Report change-list item 3.
- **Problem:** Mapping orchestration tools to `ToolSubject::None` and classifying `None` by preset is presented as M2S1-16 plus a driver decision. Currently, `evaluate_none` allows in every preset, whereas Unknown receives Exhausted handling and raw-input hard-deny checks. The proposed change therefore alters safety behavior, including the two `SendMessage` denies. A preset decision alone does not specify or authorize those semantics.
- **Fix:** Separate adapter extraction changes from policy changes. Explicitly identify the required contract amendment/CR, define each tool’s authorization behavior and retained checks, and assign exact implementation and test paths before “go.”

### 5. Minor — The p90 explanation contradicts the implementation

- **Where:** `docs/spikes/M2S1-01-orchestrator.md:240`.
- **Problem:** The report says p90 over seven blocks is the second-highest block. Replay uses nearest rank: `ceil(0.9 × 7) = 7`, so it selects the **highest**.
- **Fix:** Correct the explanation or change the percentile convention and regenerate the results.

## Checked and fine

- Local replay output matches the published 1,433-call totals, reason split, and median/p90 values.
- Active hours use timestamp gaps capped at five minutes; work blocks split on orchestrator gaps of at least 30 minutes. The single-session limitation and derived Normal/Trusted stand-ins are disclosed.
- Local subagent recordings confirm 11 gate calls per setting and Ask totals of **8 / 8 / 2**.
- The delayed trace shows `req-3` withdrawn at turn completion, late Allow returning `AlreadyResolved`, and no worker completion file. Adapter `clear_requests()` and daemon turn expiry are appropriate fix locations.
- No private transcript contents, secrets, emails, tokens, or unexpected personal paths found in committed files. Probe commands and file contents are synthetic.
- No production code changed. The spike has its own workspace and stays outside root `cargo test --workspace`.
- Review remained read-only; no live Claude sessions were started.