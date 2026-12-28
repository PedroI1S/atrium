# issue82-old-socket-file: An old socket file doesn't mean the new daemon is ready

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #82 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue82-old-socket-file`, from `dev` · Worktree: `../atrium-wt/issue82-old-socket-file`

## Goal
A daemon that fails to start is noticed, and its reason is shown, also when the socket file of an earlier daemon is still there. Read the issue in full, with its comments (`gh issue view 82 --json title,body,comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-host/src/lifecycle.rs`
- `crates/atrium-client/src/connection.rs`
- `crates/atrium-client/tests/**`, and the tests of `crates/atrium-host` for `lifecycle.rs`
- `docs/agents/handoffs/issue82-old-socket-file.md`

## What must hold
1. **`spawn_detached_wait` answers `Ok` early only for the new daemon's own socket.** A file that was there before the spawn doesn't count, whether it stays, or goes away without a new one. Mind that a new daemon removes the old file and binds a new one at the same path, that a file system can give a new file the old one's inode number, and that a daemon which is still ending may remove its file at any moment.
2. **A daemon that exits within `startup_wait` is an error with its reason**, whatever lies at the socket's path. One that is alive and hasn't bound by the deadline is `Ok`, as now.
3. **The client shows a start that fails for good** (`ConnectionState::Failed` with the reason), also with an old socket file there. `socket.exists()` alone no longer makes an error a passing one. A start that meets another daemon's lock stays a passing error, and so does every case where another daemon is starting, running or ending: go through them, the ones that #76, #78 and #79 fixed too, and say in the handoff how each is told apart. No case may be decided by a guess about time.
4. Nothing that a user sees gets slower: a start with an old file there is still ready as soon as the new daemon answers.
5. The public functions keep their signatures. If that can't be, stop and say so in the handoff.

## Tests
With the crates' own fakes and temp folders: an old socket file with a daemon that fails at once, with one that binds late, and with one that never binds; the file removed by the old daemon during the start; the client's `Failed` with the reason and an old file there; another daemon's lock still passing. Each fails without its rule; say in the handoff which change shows it. Wait on events, not on sleeps: these crates' tests must pass on a busy machine (#94 has just changed their limits).

## Not here
`crates/atrium-daemon/**` (another person's open task), `app/**`, the contracts. If the daemon's own error texts are in the way, write it in the handoff.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools, scratch programs included. No push, no merge, no other branch.
