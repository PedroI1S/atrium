<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 1 = agent/sonnet/M2S1-08-attention db85f60. 2026-12-13. -->

# M2S1-08-attention review, round 1

## Verdict

**approve** — No findings in the attention module. The implementation meets its contract, the tests exercise the required behavior, and the diff changes only owned paths. No frozen declaration changed.

## Findings

None.

## Requirements

- **§8: rank `ChecksFailed` below `CleanupUnverified` — met.** `crates/atrium-core/src/attention/mod.rs:158–168,195`; proved by `checks_failed_ranks_below_cleanup_unverified` at `crates/atrium-core/tests/m2s1_attention.rs:48`, including precedence over unread replies and oldest-first ordering.
- **§8: keep attention fields — met.** `crates/atrium-core/src/attention/mod.rs:180–190`; proved by `checks_failed_keeps_attention_fields` at `crates/atrium-core/tests/m2s1_attention.rs:106`, checking title, detail, timestamp, and fallback timestamp.
- **§8: honour `notify_checks_failed` — met.** `crates/atrium-core/src/attention/mod.rs:239–253`; proved by `notify_checks_failed_is_honoured` at `crates/atrium-core/tests/m2s1_attention.rs:127`.
- **S12 ranking promise — met.** Same ranking implementation and test above.
- **S12 notification promise: M1 rules with the workspace switch — met.** `crates/atrium-core/src/attention/mod.rs:247–253`; notification test covers focus suppression, interval boundary, disabled switch, unchanged/cleared flags, and replacement run IDs. The signature supplies the inputs needed by M2S1-07a.

## Earlier findings

Not applicable; round 1.

## Checked and fine

- All three original stubs retain their names, are implemented, and are unignored. Assertions would detect broken required behavior.
- Notification arithmetic saturates safely when the clock moves backward. These pure functions introduce no races, resource cleanup, or I/O error paths.
- Handoff behavior and ownership claims match the code.
- Task tests: **3 passed**. Clippy, all targets with `-D warnings`: **passed**.
- Full suite: **927 passed, 2 failed, 24 ignored**. Besides the excluded `d208_a_deep_cd_chain_fits_the_budget`, the unchanged policy test `r10_f3_repeated_redirects_globs_and_merged_cwds_stay_linear` failed with budget exhaustion, also when rerun alone. It does not exercise attention code. The handoff’s historical full-suite totals were therefore not reproduced.
- Working tree remained clean; no tracked files changed.
