<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 1 = agent/sonnet/M2S1-05-store bda0e90. 2026-12-13. -->

# M2S1-05-store review, round 1

## Verdict

**request changes**. Three findings remain: removal can delete records beneath a live agent session, stored attention fields can describe a different reason from the merged inbox implementation, and clearing a checks flag changes an unread reply’s timestamp. The 21 task tests and clippy pass, but the tests miss these cases.

## Findings

1. **Major — `crates/atrium-core/src/store/workspaces.rs:399`: removal ignores live agent sessions.**  
   `ensure_idle` checks runs, git operations, terminals, processes and blocks, but never `sessions`. Create a worktree thread, begin its incarnation and leave its session open: all three removal methods can archive that thread and delete its worktree record. This breaks S13’s explicit refusal while a live session belongs to the resource. The process table cannot cover this: agent sessions live in M1’s `sessions` table.  
   **Fix:** check unfinished sessions joined through their threads within the removal transaction. Test root, workspace and worktree refusal with a live session, then success after it ends. The existing `s13_remove_root_with_finished_history_only` fixture begins an incarnation without ending it, so it currently accepts this broken behavior.

2. **Major — `crates/atrium-core/src/store/writer.rs:123`: attention reason selection differs from merged M2S1-08.**  
   The store selects Approval/Question from pending counters; `/home/rodrigo/atrium/crates/atrium-core/src/attention/mod.rs:158` selects them from `ThreadState::NeedsApproval`/`NeedsInput`. For example, open an approval and then append a fatal error without resolving that approval. The thread becomes `Failed`, but the store retains the approval’s title and time; the inbox renders those fields as a Failed card. Similar disagreement occurs after unverified interruption with pending requests.  
   **Fix:** align the store’s reason selection with the merged implementation. Add integration tests covering pending approval/question followed by failure and unverified interruption, asserting both inbox reason and stored fields. `s12_approval_outranks_the_flag_and_names_are_cut` covers only a thread still awaiting approval.

3. **Minor — `crates/atrium-core/src/store/writer.rs:210`: clearing checks loses the reply’s original attention time.**  
   `reply_since` takes the latest assistant completion across the thread. With unread assistant messages at times 100 and 200, attention initially remains at 100. Set a checks flag and clear it through a newer passing verdict: the reply now gets time 200, changing its oldest-first inbox position despite never being read. Streaming output also need not begin at its completion time.  
   **Fix:** preserve the reply’s original unread timestamp durably while checks outrank it, obtaining a contract change if necessary. Test multiple unread messages, streaming output and reopening before clearing. `s12_flag_sets_and_clears_attention_fields` uses a single inline reply, masking the loss. The handoff acknowledges this approximation; it is an unresolved behavior gap.

## Requirements

Evidence below uses paths under `crates/atrium-core/`; named tests are in `tests/m2s1_store.rs`.

- **Requirement 1 — Met:** unchanged migration registered at `src/store/migrate.rs:16`; `req1_migration_0002_from_m1_database` and `req1_migration_0002_rolls_back_on_failure` prove data preservation and rollback after executing 0002’s DDL.
- **Requirement 2 — Partial:** all trait methods implemented in `src/store/workspaces.rs:1149`; CRUD, serialization and retention covered by the five `req2_*` tests and cap tests. Findings 1–3 prevent full compliance.
- **Requirement 3 — Met:** closing-write exceptions at `src/store/workspaces.rs:887`, `:988`, `:1020`, `:1077`; `req3_closing_writes_while_read_only` verifies persistence while ordinary writes refuse.
- **S2, frozen enqueue configuration — Met for store responsibility:** configuration inserted at `src/store/workspaces.rs:808` and untouched by subsequent run updates; `req2_runs_and_results_round_trip` verifies recovery of configuration and selection.
- **S12, durable enqueue order — Met:** SQLite-assigned sequence at `src/store/workspaces.rs:844`; `req2_runs_and_results_round_trip` verifies ordering.
- **S12, verdict eligibility and watermark — Met:** `src/store/workspaces.rs:950`; slow-result, non-verdict and restart/pruning tests verify ignored older outcomes and a watermark that never decreases.
- **S12, correct-turn flag setting — Met:** `src/store/workspaces.rs:1111`; `s12_late_result_for_old_turn_sets_nothing` covers stale turns.
- **S12, transactional flag setting/clearing — Met:** `src/store/workspaces.rs:963`, `src/store/writer.rs:264`; thread-column, pruning and attention-field tests cover verdict clear, TurnStarted, MarkRead and referenced-run pruning.
- **S12, attention ranking and fields — Partial:** checks rank below cleanup and above replies, and failed-check names are bounded; Findings 2–3 remain.
- **S12, notification preference — Outside store ownership:** handled by M2S1-08; no notification-policy changes here.
- **S13, atomic retirement — Met:** `src/store/workspaces.rs:1084`; `s13_retire_unverified_adds_blocks_and_deletes_row` proves rollback on duplicate block insertion, retirement and restart behavior.
- **S13, independent and uncapped blocks — Met:** `src/store/workspaces.rs:1096`; the retirement test exceeds `BLOCKS_STOP_ALL` and verifies individual acknowledgement.
- **S13, removal refusal — Partial:** `src/store/workspaces.rs:391`; active-resource tests cover listed resources but omit live sessions. Finding 1.
- **S13, finished-history deletion and archival — Met once idle:** `src/store/workspaces.rs:502`; `s13_remove_root_with_finished_history_only` verifies deleted history, cleared flags, archival and returned directories, but needs its session fixture corrected.
- **S15, finished-only pruning and rows before files — Met:** `src/store/workspaces.rs:975`, `:481`; `s15_only_finished_runs_are_pruned_rows_first` verifies retained open runs, deleted result rows and untouched files after return.
- **S15, file handling, streams and startup sweep — Outside store ownership:** appropriately left to runner/daemon tasks.
- **§3.6, uniqueness and retention caps — Met:** `src/store/workspaces.rs:532`, `:739`, `:988`, `:1020`; uniqueness and cap tests verify isolation and preservation of active records.

## Earlier findings

Not applicable: round 1.

## Checked and fine

- Frozen declarations and migration DDL are unchanged. Scope is owned paths plus the explicitly accepted `tests/store.rs` edit.
- All 19 original stubs retain their names and are enabled; two additional tests bring the total to **21 passed, zero ignored**.
- The handoff’s choices on error variants, duplicate paths, root limits, watermark preservation, first creation time, late updates, ordering, completed-turn eligibility, root-level removal blockers and additional read-only cleanup writes are supported. Slot blocks are workspace-scoped.
- The handoff accurately discloses the reply-time approximation, but that disclosure does not resolve Finding 3.
- Offline clippy with `-D warnings` passed. Full core testing finished: **298 library tests, 21 task tests and 32 store tests passed**; the only failing targets were the two documented path-sensitive policy targets.
- No files were changed or committed.
