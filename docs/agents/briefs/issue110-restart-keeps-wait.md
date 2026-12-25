# issue110-restart-keeps-wait: A failed second "Restart it" keeps the wait of the first

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #110 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue110-restart-keeps-wait`, from `dev` · Worktree: `../atrium-wt/issue110-restart-keeps-wait`

## Goal
When a call of `replace` fails, the app still connects by itself once the older daemon exits, if an earlier call was waiting for that. Read the issue in full, with its comments (`gh issue view 110 --json title,body,comments`), the rules for workers in `docs/agents/README.md`, and S16 in `docs/contracts/m2-stage1.md`.

## Owned paths
- `app/src-tauri/src/upgrade.rs`, with its unit tests
- `app/src-tauri/tests/m2s1_bridge.rs`: the two tests that ask for the old behaviour (added after the first round)
- `docs/agents/handoffs/issue110-restart-keeps-wait.md`

## What must hold
1. A call that fails in any way (`Next::Refuse`, `stop` failing, a wait that can't start) leaves a wait that was running for the same older daemon in place, or starts it again. The app then connects when that daemon exits.
2. At most one wait at a time. A newer call that succeeds takes over the wait. A reconnect, another refusal or the end of the client still cancels it, and a cancelled or superseded call never reconnects.
3. A wait is never started for a daemon that nobody asked to stop and that no earlier call was waiting for. What the person is told by each call stays as it is.
4. Nothing about which daemon may be asked to stop, or how it is checked, changes: `next`, `stop`, the pins and the lock checks stay as they are. If the fix seems to need that, stop and say so in the handoff.
5. No gap in which the older daemon's exit goes unnoticed: it may exit while the second call is being made.

## Tests
A first call that waits, a second that fails, then the daemon's exit: the app connects again by itself. The same with the exit during the second call. A failed call with no earlier wait starts none. A reconnect after the failed call ends the wait. Each fails without its rule and waits for events, not for time. Follow the tests that are there.

## Not here
`crates/atrium-client/**` (#60), the daemon's side of `Hello.replace` (M2S1-07b), the banner's texts.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
