# M1-46 handoff: Claude's withdraw timeout becomes an option (CR-M1-44)

Worker: Claude Sonnet 5.5 · Branch `agent/sonnet/M1-46-cr-m1-44-claude-withdraw-timeout-option`

## Done
- `ClaudeOptions` (`crates/atrium-agents/src/claude/adapter.rs`) has a new `pub withdraw_timeout: Option<Duration>`. Its doc comment mirrors `CodexOptions::withdraw_timeout`; the default is `None`.
- Removed the hidden `ClaudeAdapter::with_withdraw_timeout` builder and `ClaudeAdapter.withdraw_timeout`.
- Removed `Actor.withdraw_timeout` and the `withdraw_timeout` parameter of `Actor::new`. `drain_withdrawals` now reads `self.options.withdraw_timeout.unwrap_or(self.options.gate_deadline)`. Behaviour is unchanged: `None` uses `gate_deadline`, `Some(t)` uses `t` for the drain only, and `gate_deadline` is not shrunk.
- `cargo fmt --all` and `cargo check --workspace --tests` are clean. I ran no tests (D-123).
- `grep -rn with_withdraw_timeout crates app/src-tauri` (excluding `target/`) finds nothing.

## Public API change
- `ClaudeOptions` gains a public field, `withdraw_timeout`. It has no `#[non_exhaustive]` (the brief says not to add it), so any external struct literal without `..Default::default()` stops compiling. Inside the workspace, only `examples/claude-record.rs` needed the field.
- `ClaudeAdapter::with_withdraw_timeout` (`#[doc(hidden)]`) is removed. Use `ClaudeOptions { withdraw_timeout: Some(t), .. }`.
- `spikes/agent-claude` has its own separate `ClaudeOptions` type. It is untouched and out of scope.

## `ClaudeOptions` literals touched
- `crates/atrium-agents/examples/claude-record.rs` (`drive`): the only literal without `..Default::default()`. I added `withdraw_timeout: None`.
- `crates/atrium-agents/src/claude/adapter.rs`, unit tests: the literal in `withdraw_timeout_bounds_drain_without_shrinking_gate_deadline` now sets `withdraw_timeout: Some(override_timeout)`. The literal in the renamed `withdraw_timeout_option_propagates_through_start` now sets `withdraw_timeout: Some(Duration::from_millis(20))`.
- All other literals use `..ClaudeOptions::default()` or `..opts()` and needed no change: `tests/claude_adapter.rs`, `tests/gate_withdraw.rs`, `claude_opts` in `tests/M1-28-followups.rs`, the `actor` helper and the in-flight-gate test in `adapter.rs`, and the daemon's `ClaudeOptions::default()`.

## Tests changed (each keeps its assertions)
- `adapter.rs::withdraw_timeout_bounds_drain_without_shrinking_gate_deadline` (unit). The adapter is built with the option in the literal instead of the builder, and the field check is now `adapter.options.withdraw_timeout == Some(override_timeout)`. The actors set `a.options.withdraw_timeout` (and `= None` for `b`) instead of `a.withdraw_timeout`. All timing assertions (detach at exactly 11 s and at exactly 73 s, `gate_deadline` unchanged) are untouched.
- `adapter.rs::with_withdraw_timeout_propagates_through_start`, renamed `withdraw_timeout_option_propagates_through_start`. The 20 ms override is passed through `ClaudeOptions`; the doc comment and the expect message were updated. It still asserts that shutdown completes despite `gate_deadline = 600 s`, and that `["Q_PROP"]` was withdrawn.
- `adapter.rs` helper `Actor::new(...)` call sites (the `actor` helper and the in-flight-gate test): dropped the `None` argument. No assertions changed.
- `tests/M1-28-followups.rs`: three Claude tests that called `.with_withdraw_timeout(...)` now pass the value through a new helper, `claude_opts_with_withdraw(t)`. It builds `claude_opts(ClaudeOptions::default().gate_deadline)` plus `withdraw_timeout: Some(t)`, so `gate_deadline` is still the 20 s default.
  - Around line 502: timeout 1 s.
  - Around line 1701: `wait_deadline`, 150 ms.
  - Around line 2308: 20 ms.
  - Only the comments and the construction changed. No assertions were touched.
- `tests/M1-28-followups.rs` line ~2504: the Codex test already used `CodexOptions::withdraw_timeout`. It is untouched.

## For the verification task
- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace --no-fail-fast`
- Focused runs: `cargo test -p atrium-agents --lib claude::adapter::tests::withdraw_timeout` and `cargo test -p atrium-agents --test M1-28-followups`
