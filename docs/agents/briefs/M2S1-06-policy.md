# M2S1-06-policy: presets for workspace threads, and workspace rules

Issue: [PedroI1S/atrium#5](https://github.com/PedroI1S/atrium/issues/5) · Owner: Pedro
Model: Claude Opus 5.5, written by the orchestrator itself · Reviewer: Neon `high` via `agy`, read-only. The contract also names Codex, whose subscription is paused.
Go: Pedro, 2026-12-14 ("Aprovação (06)") · Branch: `agent/opus/M2S1-06-policy` · Worktree: `../atrium-wt/M2S1-06-policy` · Reaches `dev` through a pull request, after the contract change of [PedroI1S/atrium#21](https://github.com/PedroI1S/atrium/issues/21)

## Read first
- `docs/contracts/m2-stage1.md`: §2, §3.4's `policy.rs`, S1, and M2S1-06's requirements in §8.
- `docs/contracts/m1-policy-rev4.md` §1, §2, §7, §9 and §10, with D-P003's amendments.
- `docs/agents/decisions/D-P003-full-access-unread.md`.

## Goal
Every numbered requirement of **M2S1-06** in §8, with S1's **Test**.

## Owned paths
The M2S1-06 row of the contract's §2, plus this brief, the handoff and the reviews.

## Design
- **A call is a workspace call when `PolicyInput.folder` is set.** Without it every verdict is what it was, so rev 4's suites keep their meaning and a thread wired without its folder falls back to the stricter table.
- `decide` keeps its steps and its signature. Only its last step, for Clear parts no rule covers, asks S1's table, through a small type in `v4/evaluate/workspace.rs`.
- **FullAccess and Unread** (D-P003): the same one place that asks for an Unread part lets it through, with no rule named. An early exit that never ran the best-effort pass still asks.
- **Containment compares bytes exactly** (a wrong case asks). **Git metadata compares folded** (a wrong case asks too). Both fail closed.
- A Workspace rule has Home's rank, 1, and matches only its own workspace. A Home rule never matches a workspace thread.
- `ApprovalLedger::resolve` takes the `RuleScope`. The daemon builds it from the thread's `Location` and answers `Invalid` for a pairing that doesn't exist.

## Rules
- Tests first; none of the four stubs stays ignored.
- Existing suites change only where D-P003 moves a FullAccess row, each citing it, and where a struct or signature gained a field.
- No real provider, no real credential path, no test data through the shell.

## Done
Clippy with `-D warnings`, the `atrium-core` and `atrium-daemon` suites and the frontend tests pass; the handoff lists where each requirement's tests are.
