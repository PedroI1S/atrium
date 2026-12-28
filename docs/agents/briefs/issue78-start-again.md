# issue78-start-again: a start that met an ending daemon is soon repeated

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only
Issue: #78 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue78-start-again`, from `dev` · Worktree: `../atrium-wt/issue78-start-again`

## Goal
When the app starts a daemon while the old one is still ending, the new one ends because of the old one's lock. The client starts another within a few seconds, not after about 16.

## Owned paths
- `crates/atrium-client/src/connection.rs`
- `crates/atrium-client/tests/socket.rs`
- `crates/atrium-daemon/tests/start_refusal.rs` (the same case with the real `atriumd`)
- `docs/agents/handoffs/issue78-start-again.md`

## What must hold
1. While nobody listens, the start hook runs again soon after the first time, whatever it answered. `Ok` proves nothing: the hook takes the old daemon's socket file for the new one being ready.
2. It has a bound: the starts get further apart, and from the 21st attempt on they come every 20 attempts, as before.
3. A hook that refuses (`InvalidInput`), or fails for a reason that doesn't pass, still ends in `Failed` and isn't called again until asked.
4. Nothing else changes: the backoff between attempts, what counts as a passing error, and when the hook runs at all (`Unreachable` only).

## Tests
- Which attempts start a daemon, and when.
- The whole client, for both answers of the hook (`Ok`, "another daemon is already running").
- The real `atriumd` against a held lock and an old socket file.

## Not here
- `spawn_detached_wait` taking an old socket file for the new daemon's (`crates/atrium-host`), the order in which the daemon stops, #60's deadlines and #79's check.

## Never
A real provider, a real credential path, or a signal to a process that the test didn't start.
