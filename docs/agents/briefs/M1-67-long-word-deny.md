# M1-67-long-word-deny: a long word can't hide a later hard deny

Issue: [PedroI1S/atrium#29](https://github.com/PedroI1S/atrium/issues/29) · Owner: Pedro
Model: Claude Opus 5.5, in the orchestrator's session · Reviewer: Gemini 4 Neon `high`, read-only
Go: given by Pedro on 2026-12-18 (security-sensitive) · Branch: `agent/opus/M1-67-long-word-deny`, from `dev` · Worktree: `../atrium-wt/M1-67-long-word-deny`

## Read first
- Issue 29: the three lines that show the bug.
- `docs/contracts/m1-policy-rev4.md`, §1 (the order of the steps), §2 (Exhausted) and §8 (budgets).

## Goal
A line whose own words spend the compute budget keeps its hard denies, in Home and in Full Access. §1 already puts a hard deny (step 2) before Exhausted (step 5); the code never reached the commands after the costly word.

## Owned paths
- `crates/atrium-core/src/policy/v4/evaluate.rs` and `crates/atrium-core/src/policy/v4/evaluate/`;
- `crates/atrium-core/src/policy/model.rs` (`ComputeBudget`) and `crates/atrium-core/src/policy/limits.rs`;
- `crates/atrium-core/tests/m1_67_long_words.rs`, new, and the expectation in `m1_gate_bypasses.rs` that pinned the bug;
- this brief, the handoff and the reviews.

## Rules
- Tests first, and they fail on `dev`.
- Only hard denies are added. A call that has nothing to block still asks, and a call that fits the budget today gets the same verdict.
- The work stays bounded and charged before it is done (§8).
- No change to the contract. If one is needed, stop and open a `contract` issue.

## Done
The issue's "Done when", and the task gate (`docs/agents/WORKFLOW.md`).
