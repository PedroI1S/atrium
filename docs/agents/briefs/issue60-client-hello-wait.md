# issue60-client-hello-wait: The app waits as long as a full daemon may take

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #60 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue60-client-hello-wait`, from `dev` · Worktree: `../atrium-wt/issue60-client-hello-wait`

## Goal
The client waits for the daemon's answer to its `Hello` at least as long as the daemon may let the app wait for a place. Read the issue in full, with its comments (`gh issue view 60 --json title,body,comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-client/src/connection.rs`
- `crates/atrium-client/tests/**`
- `crates/atrium-client/src/delivery.rs` and `app/src/daemon/types.ts`: the comments about "too many clients" (added after the first round)
- `docs/agents/handoffs/issue60-client-hello-wait.md`

## What must hold
1. The client's wait for the answer to `Hello` is longer than the daemon's `APP_PLACE_WAIT` (`crates/atrium-daemon/src/server.rs`: `HELLO_TIMEOUT` + 1 s), with a margin for a slow machine. Say in a comment where the number comes from. Every other use of `IO_TIMEOUT` keeps its limit, unless it has the same fault: then say so in the handoff.
2. A daemon that never answers is still given up on, after the new limit and no later, and the usual backoff and start hook follow. Nothing that a user sees gets slower when the daemon answers or isn't there.
3. The checks of the peer before and after the greeting (#79), and what counts as `Unreachable`, `Refused` or gone, stay as they are.
4. The two numbers can't drift apart unnoticed: a test fails if the client's wait is not above the daemon's. If the client's tests can't see the daemon's constant without a new dependency or a change in `atrium-daemon`, use the numbers of `docs/contracts/` and say so.

## Tests
All places held by silent connections, and the app gets in on its first try. Use the test server of the crate, or tokio's paused time, so that the test needs no real 6 seconds and doesn't depend on a fast machine. It must fail with the old limit.

## Not here
`crates/atrium-daemon/**` (another person's open task) and #82's start errors.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
