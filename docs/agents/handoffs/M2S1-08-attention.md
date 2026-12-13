# Handoff: M2S1-08-attention

Status: done (one pre-existing failure outside this task, below).

## Done
- `crates/atrium-core/src/attention/mod.rs`:
  - `reason_of` returns `InboxReason::ChecksFailed` when `ThreadSummary.checks_failed` is set. It sits below `CleanupUnverified` and above `Reply`; a state that needs the user (approval, question, failed, unverified cleanup) still wins on the same thread.
  - `rank_inbox` keeps `since_ms` (`attention_since_ms`, else `updated_at_ms`), `title` and `detail` (`attention_detail`, which carries "Checks failed: <names>" as set by the store/daemon).
  - New `should_notify_checks_failed(previous, next, notify_checks_failed, focused, last_notified_ms, now_ms)`: M1's rules (not focused, `NOTIFY_MIN_INTERVAL`), gated by the workspace's `notify_checks_failed`; only a change to a new run notifies. `should_notify` keeps its signature.
- Tests in `crates/atrium-core/tests/m2s1_attention.rs`, all three stubs un-ignored and implemented: `checks_failed_ranks_below_cleanup_unverified`, `checks_failed_keeps_attention_fields`, `notify_checks_failed_is_honoured`. No M2S1-08 stub remains ignored.

## Not done / for other tasks
- Wiring in `crates/atrium-daemon/src/hub.rs` (M2S1-07a): `NotifySwitches::enabled(ChecksFailed)` is `true` there. The daemon must call `should_notify_checks_failed` with the workspace's `notify_checks_failed` and the thread's previous/next `checks_failed`.
- Setting `checks_failed` and `attention_detail` (S12 rule) is M2S1-05's.

## Test counts (`CARGO_TARGET_DIR=/home/rodrigo/.t-m2s1-08-target-dir`)
- `cargo clippy -p atrium-core --all-targets -- -D warnings`: clean.
- `cargo test -p atrium-core --no-fail-fast`: 852 passed, 1 failed, 24 ignored (the ignored are other tasks' stubs).
- `m2s1_attention`: 3 passed, 0 ignored.
- The 1 failure is `m1_57_follow_ups::d208_a_deep_cd_chain_fits_the_budget` (policy, expects `AskFixed`, gets `Ask(Exhausted)`). It fails identically with this task's changes stashed, so it is on `dev` and not from this task.
