# contract-unfinished-incarnations review, round 1 (Neon)

## Verdict

**request changes**

## Findings

1. **`docs/contracts/m1.md:9` ([m1.md](../../../docs/contracts/m1.md#L9)) — "which no other list shows to recovery" is untrue when a process is recorded.**
   - **Why it is wrong:** Recovery (`upkeep::recover`, [upkeep.rs](../../../crates/atrium-daemon/src/upkeep.rs#L44-L50)) reads `Store::live_processes` before `Store::unfinished_incarnations` and `Store::threads`. `live_processes` ([reader.rs](../../../crates/atrium-core/src/store/reader.rs#L165-L179)) selects from `sessions WHERE process IS NOT NULL AND ended_ms IS NULL` with no filter on `threads.archived` or `events`.
   - **Concrete case:** A thread begins incarnation 1 (`begin_incarnation`), records its provider process (`set_process(..., Some(id))`), is archived before any event is stored, and the daemon crashes (the exact setup of `an_archived_session_without_events_gets_its_process_cleanup` on `agent/opus/issue66-archived-session`). At startup, `Store::live_processes` **does** show `(thread_id, 1, id)` to recovery. Only when no process was recorded (`sessions.process IS NULL`) or `sessions.ended_ms` is already set (e.g. an earlier failed recovery wrote `Signal::Recovered` before `SessionEnded`) does `live_processes` omit it too; `Store::threads` ([codec.rs](../../../crates/atrium-core/src/store/codec.rs#L131-L135)) always omits archived threads, and `upkeep::recover` only closes sessions from `unfinished_incarnations` and `threads`.
   - **Fix:** Align the revision note with [lib.rs](../../../crates/atrium-core/src/lib.rs#L229-L231), e.g.:
     > `**Revision 3.3 (#84, 2026-12-24):** changed: §10 (`Store::unfinished_incarnations` also returns an archived thread's current incarnation without events, which `Store::threads` leaves out and `Store::live_processes` misses whenever no process is recorded or `ended_ms` is already set). Marked "(rev 3.3)".`

## Already on dev

- **[m1.md](../../../docs/contracts/m1.md#L5) vs [m1.md](../../../docs/contracts/m1.md#L182):** The Revision 3.1 header note lists only `§6.2, §8, §9` (`CR-09, CR-12, CR-13, CR-14 and CR-15`), while §10's recovery bullet is tagged `(rev 3.1, CR-10, D-067)`.
- **[upkeep.rs](../../../crates/atrium-daemon/src/upkeep.rs#L57-L65) and [upkeep.rs](../../../crates/atrium-daemon/src/upkeep.rs#L88-L95):** If a thread is stopped/archived while `Starting` (state becomes `Ended`) and the daemon dies before `set_process` finishes recording the spawned provider process, recovery sees no `live_processes` entry and derives `Cleanup::Verified` from `Ended`, even though the provider process may still be running.

## Checked and fine

- **Text equivalence and query match:** [lib.rs](../../../crates/atrium-core/src/lib.rs#L229-L232) and [m1.md](../../../docs/contracts/m1.md#L182) specify the same set as the SQL query in `crates/atrium-core/src/store/reader.rs` on `agent/opus/issue66-archived-session`: incarnation 0 excluded (incarnations start at 1 per [m1.md](../../../docs/contracts/m1.md#L119) and [lib.rs](../../../crates/atrium-core/src/lib.rs#L150-L152)); only the current incarnation and its own events considered (resumed incarnations match correctly); listed and archived threads with events and no `SessionEnded` included; zero-event current incarnations included only when archived; any current incarnation with `SessionEnded` excluded; `sessions.ended_ms` not filtered.
- **No stale contracts, module docs, or comments on `dev`:** `git grep unfinished_incarnations` and `git grep -i "zero-event"` show no other contract or module doc stating the old rule; `upkeep.rs` and `crates/atrium-core/tests/store.rs:2035` are updated on the issue 66 branch, and `docs/agents/` hits are historical CR-10 / M1-15 records. (The `store.rs:2102-2103` test comment refers in context to listed thread `a`.)
- **No broken contract promises to callers:** `upkeep::recover` is the only production caller; listed zero-event threads remain excluded, and returning archived zero-event current incarnations preserves read-only recovery, CR-09 unverified-cleanup handling, archived/inbox invisibility, and S13 workspace/root removal.
- **Revision note metadata:** Section `§10`, number `Revision 3.3` / `(rev 3.3)`, issue `#84`, and date `2026-12-24` are all right, and the phrasing is plain English aside from Finding 1.
