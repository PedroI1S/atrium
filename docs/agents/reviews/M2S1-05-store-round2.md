<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 2 = agent/sonnet/M2S1-05-store be16f9a. 2026-12-13. -->

# M2S1-05-store review, round 2

## Verdict

**request changes**. All three earlier implementation findings are fixed, and I found no further implementation defect. One Nit remains in the handoff’s validation claims. Under D-120’s strict gate, it needs correction before approval.

## Findings

1. **Nit — `docs/agents/handoffs/M2S1-05-store.md:30`: inconsistent validation report.** Line 30 claims the full daemon suite passes, while line 50 says daemon tests were not run. The cited core-only command cannot establish a daemon result. Line 31 also lists three ignored M2S1-08 stubs, but those tests are now enabled and pass. **Fix:** record the actual daemon validation command and result, reconcile the contradictory statement, and update the ignored-test inventory.

## Requirements

Paths below are relative to `crates/atrium-core`. Named tests are in `tests/m2s1_store.rs`.

- **Req 1 — Met:** migration registration at `src/store/migrate.rs:16`; both `req1_migration_0002_*` tests prove M1 data preservation and transactional rollback.
- **Req 2 — Met:** all trait methods implemented at `src/store/workspaces.rs:1151`; five `req2_*` round-trip tests cover records, updates, reads and removal.
- **Req 3 — Met:** closing-write exceptions at `src/store/workspaces.rs:897`, `:998`, `:1030`, `:1087`; `req3_closing_writes_while_read_only` verifies accepted cleanup and refused ordinary writes.
- **S2, frozen enqueue configuration — Met:** `src/store/workspaces.rs:818`; `req2_runs_and_results_round_trip` verifies persisted configuration and selection.
- **S12, durable enqueue order — Met:** `src/store/workspaces.rs:849`; run round-trip test verifies sequence ordering.
- **S12, verdict eligibility and monotonic watermark — Met:** `src/store/workspaces.rs:940`; slow-failure, non-verdict and restart/pruning tests cover eligibility and watermark preservation.
- **S12, correct-turn flag — Met:** `src/store/workspaces.rs:1121`; `s12_late_result_for_old_turn_sets_nothing` covers stale turns.
- **S12, transactional verdict clearing — Met:** `src/store/workspaces.rs:960`; `s12_flag_sets_and_clears_attention_fields` verifies flag and attention updates.
- **S12, TurnStarted/MarkRead clearing — Met:** `src/store/writer.rs:915`, `:714`; thread-column and attention-field tests verify both paths.
- **S12, referenced-run pruning — Met:** `src/store/workspaces.rs:491`; `s12_pruning_the_referenced_run_clears` verifies clearing.
- **S12, attention ordering and detail — Met:** `src/store/writer.rs:140`, `:229`; reason-matching and approval/truncation tests verify inbox agreement and bounded failed-check names.
- **CR-34, durable reply time — Met:** `src/store/writer.rs:54`, `:166`; `s12_reply_time_survives_the_flag` covers streaming, multiple unread messages, reopening and output arriving under a flag.
- **S12, notification preference — Outside store ownership:** implemented by merged M2S1-08.
- **S13, atomic retirement — Met:** `src/store/workspaces.rs:1094`; retirement test proves rollback on duplicate-block failure and durable disposition.
- **S13, independent uncapped blocks — Met:** `src/store/workspaces.rs:1105`; retirement test exceeds `BLOCKS_STOP_ALL` and verifies individual acknowledgement across restart.
- **S13, removal refusal — Met:** `src/store/workspaces.rs:391`, including live sessions at `:426`; active-resource and live-session tests cover refusal and subsequent cleanup.
- **S13, finished-history deletion and archival — Met:** `src/store/workspaces.rs:512`; `s13_remove_root_with_finished_history_only` verifies deletion, archival and returned log directories.
- **S15, finished-only pruning and rows before files — Met:** `src/store/workspaces.rs:978`, `:491`; pruning test verifies retained active runs, deleted rows/results and untouched files.
- **S15, unlinking, open streams and startup sweep — Outside store ownership:** caller/daemon responsibilities.
- **§3.6, unique paths and retention caps — Met:** `src/store/workspaces.rs:539`, `:749`, `:998`, `:1030`; uniqueness and cap tests verify isolation and active-record preservation.

## Earlier findings

1. **Fixed:** removal now refuses unfinished sessions, including sessions of archived threads.
2. **Fixed:** stored attention reason selection matches the merged `attention::reason_of`.
3. **Fixed:** CR-34 preserves the unread reply’s original timestamp while checks outrank it.

## Checked and fine

- All 19 original task stubs retain their names and are enabled; **24 task tests pass, none ignored**.
- Offline clippy passes with `-D warnings`.
- Full core testing: **298 library tests and 32 store tests pass**. Only the two documented path-sensitive targets fail.
- Migration 0002 works on an M1 database with data; forced failure rolls it back.
- Handoff implementation choices are consistent with the contract, including completed-turn eligibility, watermark preservation, cleanup writes while read-only and workspace-scoped slot blocks.
- Scope matches owned paths plus the authorized exceptions. Frozen changes are limited to accepted CR-34.
- The eight daemon fake-migration fixtures correctly reserve version 2 for real 0002, move the fake migration to 3, and retain schema version 2.
- No tracked files were changed; no commit was made.
