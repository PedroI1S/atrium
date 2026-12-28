# issue79-daemon-gone-in-check: a daemon that exits while it is checked is tried again

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #79 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue79-daemon-gone-in-check`, from `dev` · Worktree: `../atrium-wt/issue79-daemon-gone-in-check`

## Goal
A daemon that exits while it is checked is tried again. Read the issue in full, with its comments (`gh issue view 79 --comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-client/src/lib.rs`, `crates/atrium-client/src/connection.rs`
- `crates/atrium-client/tests/socket.rs`, `crates/atrium-client/tests/m2s1_client.rs`
- `app/src-tauri/src/upgrade.rs`, `app/src-tauri/tests/m2s1_bridge.rs`
- `docs/agents/handoffs/issue79-daemon-gone-in-check.md`

## What must hold
1. A daemon that is **proven** to have exited, or to have closed the connection, while the app checks it counts as `Unreachable`: the client tries again with its backoff and start hook, as for a daemon that closes before it answers `Hello` (#76, #78). It holds for both checks: before `Hello`, and the second one after the greeting.
2. **Anything not proven stays refused** (S16 of `docs/contracts/m2-stage1.md`): a wrong path, owner or mode, another process in the lock file, a lock that nobody holds while the peer still lives, an error that has another cause. The message in the window and the line in the log stay as they are for these.
3. The proof comes from the connection itself or from the pinned process, never from a pid that could have been used again, never from the text of an error, and never from the lock file alone.
4. Nothing is sent to a peer that failed the check, whether it is gone or not. No peer gets further than before: at most, a refusal becomes another try. Say in the handoff what a hostile process on the socket can do with that (it could already close before it answers), and why it is no worse.
5. `replace_hello` and `Upgrade::replace` keep their behaviour: an old daemon that has gone there is still handled by `Upgrade::next`, and no replacement is reported as done that wasn't.
6. macOS under the interim rule behaves as before (`Unsupported` passes). The type that carries "gone" must also serve #11, which adds the real check there.
7. No loop without a wait: a daemon that always exits during the check is met with the usual backoff.

## Tests
The client with a scripted check that answers "gone" once, at the first and at the second check, and then passes; the same with a refusal, which must stay final; and on Linux (CI) a real process that exits between `connect` and the check. This Mac can't build for Linux: keep the decision in code that both systems compile and test.

## Not here
`crates/atrium-host/src/peer.rs` (contract PR #45 and #11 own it). If the proof can't be had without it, stop and write down what you need. #60's deadlines and #82's start errors.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or test data in a shell heredoc. No push, no merge, no other branch.
