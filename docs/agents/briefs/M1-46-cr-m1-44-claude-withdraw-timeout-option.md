# M1-46-cr-m1-44-claude-withdraw-timeout-option: Claude's withdraw timeout becomes an option (CR-M1-44)

Model: Claude Sonnet 5.5, as a Claude Code subagent on rodrigo's plan · Reviewer: Codex GPT-6.1 Sol `high`, read-only (D-124)
Go: D-187 (rodrigo: "do what you can of M1") · Branch: `agent/sonnet/M1-46-cr-m1-44-claude-withdraw-timeout-option`, cut from `dev` · Worktree: `../atrium-wt/M1-46-cr-m1-44-claude-withdraw-timeout-option`

## The change request (CR-M1-44 in `docs/agents/m1-must-fix.md`, from M1-44's handoff, D-172)
Claude's adapter has a `#[doc(hidden)]` builder, `ClaudeAdapter::with_withdraw_timeout`, that bounds only `drain_withdrawals` without shrinking `gate_deadline`. Codex already has this as a public option, `CodexOptions::withdraw_timeout: Option<Duration>`. Make Claude match it.

## Goal
1. Add `pub withdraw_timeout: Option<Duration>` to `ClaudeOptions` (`crates/atrium-agents/src/claude/adapter.rs`), documented like `CodexOptions::withdraw_timeout` (read it and mirror its doc comment and default), defaulting to `None` (the drain then uses `gate_deadline`, as today).
2. The adapter reads the timeout from its options. Remove the hidden `withdraw_timeout` field on `ClaudeAdapter` and the `with_withdraw_timeout` method. Behaviour must not change: `None` → `gate_deadline`, `Some(t)` → `t` for the drain only.
3. Update every caller:
   - the tests in `crates/atrium-agents/tests/M1-28-followups.rs` that call `.with_withdraw_timeout(...)`;
   - the unit test `withdraw_timeout_bounds_drain_without_shrinking_gate_deadline` in `adapter.rs`;
   - every `ClaudeOptions { … }` struct literal in the workspace (`crates/`, `app/src-tauri/`, examples) that doesn't already end in `..Default::default()`.
   Each test must keep asserting what it did. List each changed test in the handoff.
4. `ClaudeOptions` is public and has no `#[non_exhaustive]`. Don't add it; note the API change in the handoff.

## Owned paths
- `crates/atrium-agents/src/claude/adapter.rs`, `crates/atrium-agents/tests/M1-28-followups.rs`, and any other file that only needs the new field in a `ClaudeOptions` literal.
- The handoff `docs/agents/handoffs/M1-46-cr-m1-44-claude-withdraw-timeout-option.md`.

## Rules
- Follow the worker rules in `docs/agents/README.md`. Under D-123, run only `cargo fmt --all` and `cargo check --workspace --tests`. No `cargo test`: the orchestrator verifies.
- Never put test data in shell heredocs. Commit in small steps. Never push, merge or switch branches.

## Definition of Done (the orchestrator's verification)
- [ ] fmt, workspace clippy, and `cargo test --workspace --no-fail-fast` clean.
- [ ] No `with_withdraw_timeout` left anywhere; `ClaudeOptions::withdraw_timeout` documented; behaviour unchanged.
- [ ] Review: approve with no findings (D-120).
