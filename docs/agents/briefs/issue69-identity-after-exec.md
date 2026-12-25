# issue69-identity-after-exec: A process is recognised again after it runs another program (#69, first point)

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #69 · Go: Pedro, 2026-12-24 · Branch: `agent/opus/issue69-identity-after-exec`, from `dev` · Worktree: `../atrium-wt/issue69-identity-after-exec`

## Goal
After a crash of the daemon, recovery recognises its own process even if that process has replaced itself with another program (`exec`), without ever accepting a process that isn't its own. This is the issue's first point; the rest is on `dev`. Read the issue in full, with its comments (`gh issue view 69 --json title,body,comments`), and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `crates/atrium-host/src/supervise.rs`
- `crates/atrium-host/tests/**` except `adversarial_supervise.rs` (#94 has it)
- `docs/agents/handoffs/issue69-identity-after-exec.md`

## What must hold
1. **First find out what is affected**, from the code and the systems' documentation, and with small tests where the crate allows them: `sh -c 'sleep 3'`, macOS's `/bin/sh` and `/usr/bin/git`, a script with `#!/usr/bin/env`. The handoff says for each: affected or not, and how you know.
2. **A reused pid is never accepted, and never killed.** Say exactly why pid, group and start time identify a process on macOS and on Linux (the units of the start time, whether a new process can get the same three, what a hostile process of the same user could do), and what else the kernel keeps across `exec` (for example the session, the parent, the audit token's pid version, the pid namespace).
3. What is `Verified` today stays so. What is `Unverified` today may become `Verified` only when the identity is proven. Peer checks (S16, `verify_app_peer`, `verify_daemon_peer`) keep requiring the executable.
4. Records that are already stored stay readable, and an old record is never trusted more than today.
5. **A contract or a stored type that must change** (`ProcessIdentity`, `kill_recorded`, S13, `docs/contracts/m1.md`): don't change it. Write the exact text and types that you need in the handoff, with the reasons, and stop there. Pedro decides whatever changes when Atrium kills a process (D-013).

## Tests
A process that Atrium started and that then runs another program is ended by recovery; one with the same pid but another start time or group is not. Every test signals only processes that it started. Linux tests run only in CI: keep the decision itself in code that both systems compile and test.

## Not here
#101's gaps, `crates/atrium-checks/**`, `crates/atrium-daemon/**`.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
