# Rev 4 integrated policy review (contract §13 step 5), round 4

Reviewer: Codex GPT-6.1 Sol `high`, read-only, on P5's branch at `ae139b0` (round 14: the M1 demo's real-home defect). **Count: 4 → 3 → 0 → 0.**

## Verdict

**approve** at `ae139b0`. Finding count: **4 → 3 → 0 → 0**.

Read-only review; no files modified.

## Findings

None confirmed.

Round 14 closes the real-home defect consistently with **D-145 and contract §5/§8**: member walks share one bounded aggregate allowance without consuming root-establishment or `.ssh` caps. Protected names and root identities remain checked; an uncollected hard-linked file still receives Ask under **§1 step 4**.

The previous fixes remain closed. No additional concrete defect was confirmed in verdict precedence, traversal provenance, rule coverage, exhaustion handling, approval persistence, validation, or Settings text (**§1–§2, §7–§11**).

## Test gaps

The new regressions exercise `SessionGate` and the daemon. A combined fixture with several oversized directory trees and folded root spellings would strengthen coverage; no failing case was established.

Builds and fixture-writing tests were not rerun during this read-only review. The separate orchestrator verification remains the execution evidence.
