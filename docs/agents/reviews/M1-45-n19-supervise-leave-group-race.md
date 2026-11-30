## Verdict

approve

## Findings

None. Both N19 races are addressed:

- Both callers send the stdin byte after `spawn_group` returns. The pipe retains an early byte until the helper reads it, so this introduces no ordering deadlock.
- `LEFT` remains explicitly flushed, and old-group disappearance is checked every 10 ms with a 2 s deadline.

The tests retain the moved-leader identity check, kill assertions, both-group cleanup assertions, blocking leader-reaped assertion, and existing termination time bounds. The added sleep is condition polling. No `src/` files or `cfg` blocks changed; the added APIs work on both platforms.

## Test gaps

The verification log currently records `FMT_OK` and the start of clippy, with no completed clippy, test, or stress results. The handoff reports a successful Linux build; macOS build and runtime verification remain unconfirmed.

No files were modified.