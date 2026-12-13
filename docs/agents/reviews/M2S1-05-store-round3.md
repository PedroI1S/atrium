<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 3 = agent/sonnet/M2S1-05-store be2e223. 2026-12-13. -->

# M2S1-05-store review, round 3

## Verdict

**approve** (no findings of any severity). The round 2 handoff Nit is fixed. `git diff be16f9a..HEAD` changes only the handoff; no code, tests or frozen declarations changed. Its corrected claims match the implementation, test inventory and supplied verification result. The unchanged implementation retains round 2’s approval.

## Findings

None.

## Requirements

Evidence paths below are relative to `crates/atrium-core`; named tests are in `tests/m2s1_store.rs`. Implementation conclusions carry forward from round 2.

- **Req 1 — Met:** `src/store/migrate.rs:16`; both `req1_migration_0002_*` tests cover populated M1 migration and forced rollback.
- **Req 2 — Met:** `src/store/workspaces.rs:1151`; five `req2_*` tests cover the store methods and persisted records.
- **Req 3 — Met:** `src/store/workspaces.rs:897`, `:998`, `:1030`, `:1087`; `req3_closing_writes_while_read_only` covers cleanup exceptions and refused ordinary writes.
- **S2, frozen configuration — Met:** `src/store/workspaces.rs:818`; `req2_runs_and_results_round_trip`.
- **S12, durable enqueue order — Met:** `src/store/workspaces.rs:849`; run round-trip test verifies sequence ordering.
- **S12, verdict eligibility and watermark — Met:** `src/store/workspaces.rs:940`; slow-failure, non-verdict and restart/pruning tests.
- **S12, correct-turn flag — Met:** `src/store/workspaces.rs:1121`; `s12_late_result_for_old_turn_sets_nothing`.
- **S12, transactional flag and attention updates — Met:** `src/store/workspaces.rs:960`; `s12_flag_sets_and_clears_attention_fields`.
- **S12, TurnStarted/MarkRead clearing — Met:** `src/store/writer.rs:915`, `:714`; thread-column and attention-field tests.
- **S12, referenced-run pruning — Met:** `src/store/workspaces.rs:491`; `s12_pruning_the_referenced_run_clears`.
- **S12, attention ordering and bounded detail — Met:** `src/store/writer.rs:140`, `:229`; reason-matching and approval/truncation tests. Selection matches the merged `attention/mod.rs:158`.
- **CR-34, durable unread-reply time — Met:** `src/store/writer.rs:54`, `:166`; `s12_reply_time_survives_the_flag`.
- **S12, notification preference — Outside store ownership:** merged M2S1-08 responsibility.
- **S13, atomic retirement — Met:** `src/store/workspaces.rs:1094`; retirement test covers rollback and durable retirement.
- **S13, independent uncapped blocks — Met:** `src/store/workspaces.rs:1105`; retirement test exceeds `BLOCKS_STOP_ALL` and checks individual acknowledgement across restart.
- **S13, removal refusal — Met:** `src/store/workspaces.rs:391`, `:426`; active-resource and live-session tests.
- **S13, history deletion and archival — Met:** `src/store/workspaces.rs:512`; `s13_remove_root_with_finished_history_only`.
- **S15, finished-only pruning and rows before files — Met:** `src/store/workspaces.rs:978`, `:491`; `s15_only_finished_runs_are_pruned_rows_first`.
- **S15, unlinking, open streams and startup sweep — Outside store ownership:** caller/daemon responsibilities, correctly identified in the handoff.
- **§3.6, unique paths and retention caps — Met:** `src/store/workspaces.rs:539`, `:749`, `:998`, `:1030`; uniqueness and retention-cap tests.

## Earlier findings

1. **Round 2 Nit — Fixed:** handoff lines 31–34 separately identify core and daemon validation, correct the ignored-test inventory, and remove the contradictory daemon “not run” statement.
2. **Earlier live-session removal finding — Remains fixed:** implementation and test unchanged.
3. **Earlier attention-reason mismatch — Remains fixed:** implementation matches merged inbox selection.
4. **Earlier reply-time loss — Remains fixed:** CR-34 and its regression test unchanged.

## Checked and fine

- Only `docs/agents/handoffs/M2S1-05-store.md` changed since `be16f9a`.
- All 24 task tests remain enabled; the revised table includes the three earlier regression tests.
- The handoff’s silent-contract decisions remain consistent with round 2’s accepted assessment.
- The historical reply-time approximation is explicitly marked as superseded by CR-34.
- Scope and frozen-contract exceptions remain those accepted in round 2; no new exceptions appeared.
- Used the supplied merged verification result: **1,638 Rust tests passed, zero failed**. No tests were rerun.
- No files were edited and no commit was made.
