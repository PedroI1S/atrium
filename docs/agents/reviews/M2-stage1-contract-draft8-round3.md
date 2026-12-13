<!-- Reviewer: GPT-6 Astra via Codex, read-only. Round 3 of draft 8 = agent/orchestrator/M2S1-contract-draft8 0035b3a..56235e0. 2026-12-13. -->

# M2 stage 1 contract draft 8 review, round 3

## Verdict

**approve** — no findings of any severity. The amendment and contract code are ready to freeze under D-245. Round 3 resolves the remaining ordering, ownership and stub-label issues. The interim macOS behavior is explicitly bounded, and the timing requirements and consumer handling are sufficiently specified for implementation.

## Findings

None.

## Earlier findings

- **Round 2, finding 1: Fixed** — contract lines 1109 and 1122 assign the Mac integration check to the orchestrator at the stage gate, after 10, 15 and 18 merge.
- **Round 2, finding 2: Fixed** — contract line 66 restricts 04 to `m2s1_{pty,supervise}.rs`; daemon-peer tests retain their separate owners.
- **Round 2, finding 3: Fixed** — shared host, client and bridge test bodies name both 09 and macOS owner 18, matching their platform-specific ignore attributes.
- **Round 1, finding 2: Fixed** — contract lines 82 and 817–819 specify ownership transfers and shared capability constants; the later integration gate removes the completion-order conflict.
- **Round 1, finding 8: Fixed** — final-verification stubs have platform-specific owners; interim macOS tests belong to 09, with removal assigned to 18.

## Checked and fine

- The operative freeze conditions, 20-task count, ownership transfers and dependency order are consistent. Appendix A describes the historical draft-7 rule; Appendix B records its replacement.
- Interim macOS connections permit only `Unsupported`. Other failures remain failures. Protocol ≥3 replacement preserves daemon-side app authentication; protocol 2 sends nothing, and neither path permits pid-directed signals.
- The stage gate requires 18 before `main` moves. Stable installation checks the **resolved target commit’s** platform constant, including when a newer checkout installs an older revision.
- CR-27 defines observation clocks, independent block timing, stop/session-end boundaries, unknown durations, incarnation reset and deterministic replay.
- M2S1-17’s requirements are testable within its owned paths, including normalizer interfaces, fixture replay, existing golden-output updates and transcript rendering.
- Mechanical field additions preserve existing assertion conditions. Omitted `elapsed_ms` preserves M1 JSON shapes; old stored events require no migration.
- Empty-`Inline` reasoning and durations survive storage, cache and both exports. Transcript presentation is explicitly assigned to 17 with stubs.
- **Six focused tests passed:** three export tests, store/reopen preservation, client-cache preservation and protocol serde shapes. Full verification and macOS execution were not performed.
- No tracked files were changed; no commit was made.
