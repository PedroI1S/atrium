# issue76-exiting-daemon: a daemon that has just gone is tried again

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only
Issue: #76 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue76-exiting-daemon`, from `dev` · Worktree: `../atrium-wt/issue76-exiting-daemon`

## Goal
On macOS, a daemon that closes its socket between the client's `connect` and its question "who is there?" counts as gone (`Unreachable`, tried again), not as an unverified daemon (`Failed`, which waits for a click).

## Owned paths
- `crates/atrium-client/src/connection.rs`
- `crates/atrium-client/tests/socket.rs`, `crates/atrium-client/tests/m2s1_client.rs`
- `docs/agents/handoffs/issue76-exiting-daemon.md`

## What must hold
1. A connection whose other end closed before it could be named is `Unreachable`, for both roles.
2. Only the error that says so (`ENOTCONN`) counts. Any other failed lookup is refused as today, and so is a peer that is named and has another user, with the same messages.
3. No `Hello` goes to a peer that wasn't named.
4. S16 stays as it is: the `PeerCheck` still runs on every `App` connection that has a named peer, and its refusals are final.

## Tests
- Each outcome of the lookup, for both roles.
- What the system answers for a connection that was closed (macOS and Linux differ).
- The whole client against a daemon that accepts and closes at once, several times, and then welcomes it. It fails without the fix on macOS.

## Not here
- `Old::gone` and the rest of `upgrade.rs`, the daemon, and the deadlines of #60.
- What the macOS check of M2S1-18 (#11) does when the peer exits while it runs. The check doesn't look at the connection yet.

## Never
A real provider, a real credential path, or a signal to a process that the test didn't start.
