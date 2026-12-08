<!-- Reviewer: GPT-6 Astra via codex exec, read-only. Draft 7 = agent/orchestrator/M2-stage1-contract @ 5f65aaa. 2026-12-08. -->

# M2 stage 1 contract review, round 7

## Verdict

**approve**

No findings of any severity. Draft 7 resolves the round 6 specification gap. Its cross-task interfaces, ownership across the 18 tasks, limits, and testable acceptance requirements are sufficiently precise for parallel dispatch **after §8’s existing pre-freeze gates pass**, including Pedro’s macOS demonstration and review of generated contract code. The scope cuts remain compatible with PLAN §5 and the move-in: manual Checks replaces Mark ready and check-driven thread states; S18’s base comparison supports committed-worker review without single-commit browsing; free-text refs replace the branch list; managed slots preserve shared-build verification without a user-chosen folder; persistent PR links are unnecessary. Daemon authentication **is retained**, not deferred to M8. I found no additional move-in gap, ownership conflict, untestable requirement, or regression in rev 4/D-218, presets, commit semantics, push/merge binding, S9 or S13. Review was read-only.

## Findings

None.

## Round 6 finding

**Fixed** — S16 steps 2–6 bind inspection to the audit token’s `pidversion` and retained `p_uniqueid`, specify region selection, and require path/device/inode equality with the same checked descriptor; refusal tests and §8’s mandatory macOS demonstration cover the remaining implementation validation. Apple’s implementation supplies those identity fields and changes the identity version on exec. [Process inspection](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/proc_info.c), [exec implementation](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_exec.c).

## Open questions

The three questions are in **§7**, not §11.

1. **Q1 — Agree:** the preset table fills uncovered parts while preserving rev 4’s per-part authorization, higher-priority restrictions, and D-218/D-219’s floor; Pedro’s confirmation remains required.
2. **Q2 — Agree:** explicit configuration trust, stored execution snapshots, re-trust handling, and opt-in automatic checks fit stage 1 and its move-in.
3. **Q3 — Agree:** retain S16. Connection verification and authenticated self-stop are sufficient for the documented stage-1 boundary, subject to the mandatory macOS demonstration before freeze. Rejecting a simple SecCode-only comparison is justified: path-based static-code inspection alone does not establish identity with the descriptor whose ownership/mode was checked. [Apple’s static-code API](https://github.com/apple-oss-distributions/Security/blob/main/OSX/libsecurity_codesigning/lib/SecStaticCode.h). Refusing a replaced development daemon on macOS is an acceptable fail-closed tradeoff: manual quit/restart is explicit, and S17’s versioned stable installation preserves the move-in workflow.