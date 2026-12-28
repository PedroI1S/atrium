# contract-unfinished-incarnations review, round 2 (Neon)

## Verdict

**approve**

## Findings

None.

## Already on dev

- [m1.md](../../../docs/contracts/m1.md#L5) vs [m1.md](../../../docs/contracts/m1.md#L138): The Revision 3.1 header now names `§10 (..., CR-10)`, while its lead-in and `§6.2` list still omit `D-067` and `CR-08` (`Store::launch` on line 138, tagged `(rev 3.1, CR-08, D-067)`).
- [upkeep.rs](../../../crates/atrium-daemon/src/upkeep.rs#L54-L66) and [upkeep.rs](../../../crates/atrium-daemon/src/upkeep.rs#L84-L96): If a thread is stopped/archived while `Starting` (state becomes `Ended`) and the daemon dies before `set_process` finishes recording the spawned provider process, recovery sees no `live_processes` entry and derives `Cleanup::Verified` from `Ended` even though the provider process may still be running.

## Checked and fine

- **Round 1 fixes verified against `live_processes` and `threads`:** [m1.md](../../../docs/contracts/m1.md#L9) accurately reflects `Store::threads` ([reader.rs](../../../crates/atrium-core/src/store/reader.rs#L109) → [codec.rs](../../../crates/atrium-core/src/store/codec.rs#L131-L139), `WHERE t.archived = 0`) and `Store::live_processes` ([reader.rs](../../../crates/atrium-core/src/store/reader.rs#L165-L182), `WHERE process IS NOT NULL AND ended_ms IS NULL`, with `ended_ms` set by `Signal::Exited`, `Signal::Recovered`, and `SessionEnded` in [writer.rs](../../../crates/atrium-core/src/store/writer.rs#L649-L660) and [writer.rs](../../../crates/atrium-core/src/store/writer.rs#L1124-L1130)). [m1.md](../../../docs/contracts/m1.md#L5) now names `§10 (recovery closes every unfinished current incarnation, CR-10)`, matching `(rev 3.1, CR-10, D-067)` at [m1.md](../../../docs/contracts/m1.md#L182).
- **Text equivalence and query match:** [lib.rs](../../../crates/atrium-core/src/lib.rs#L229-L232) and [m1.md](../../../docs/contracts/m1.md#L182) state the exact same set as `reader::unfinished_incarnations` on `agent/opus/issue66-archived-session`: incarnation 0 excluded (incarnations start at 1 per [lib.rs](../../../crates/atrium-core/src/lib.rs#L150-L152) and [m1.md](../../../docs/contracts/m1.md#L119)); only the current incarnation and its own events considered (resumed incarnations match correctly); listed and archived threads with events and no `SessionEnded` included; zero-event current incarnations included only when archived; any current incarnation with `SessionEnded` excluded; `sessions.ended_ms` not filtered.
- **No stale contracts, module docs, or comments on `dev`:** `git grep unfinished_incarnations` and `git grep -i "zero-event"` show no other active contract, module doc, or comment still stating the old rule outside what `agent/opus/issue66-archived-session` updates ([upkeep.rs](../../../crates/atrium-daemon/src/upkeep.rs#L28-L29), [upkeep.rs](../../../crates/atrium-daemon/src/upkeep.rs#L77-L79), and [store.rs](../../../crates/atrium-core/tests/store.rs#L2035); [store.rs](../../../crates/atrium-core/tests/store.rs#L2102-L2103) refers in context to listed thread `a`, and `docs/agents/` hits are historical CR-10/M1-15 records).
- **No broken caller promises:** `upkeep::recover` ([upkeep.rs](../../../crates/atrium-daemon/src/upkeep.rs#L53)) is the only production caller; listed zero-event threads remain excluded, and closing archived zero-event current incarnations preserves read-only recovery, CR-09 unverified-cleanup transitions, archived/inbox invisibility, idempotent restarts, and S13 workspace/root removal ([workspaces.rs](../../../crates/atrium-core/src/store/workspaces.rs#L425-L431)).
- **Revision note metadata and wording:** Section `§10`, number `Revision 3.3` / `(rev 3.3)`, issue `#84`, and date `2026-12-24` are right, and both notes read in plain English.
