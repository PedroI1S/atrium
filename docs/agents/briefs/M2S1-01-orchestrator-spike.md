# M2S1-01-orchestrator-spike: can the orchestrator loop run inside Atrium?

Model: Claude Opus 5.5, as a Claude Code subagent on rodrigo's machine · Reviewer: Codex (GPT-6.1 Sol), read-only (cross-provider)
Go: D-222 (rodrigo; the contract lets M2S1-01 start on approval) · Branch: `agent/opus/M2S1-01-orchestrator-spike`, from `dev` · Worktree: `../atrium-wt/M2S1-01-orchestrator-spike`

## Why
At M2 stage 1's gate the project moves into Atrium (contract `docs/contracts/m2-stage1.md` §6, PLAN §8.7): the orchestrator becomes a Claude Code thread **inside Atrium**, driven through Atrium's Claude adapter (`crates/atrium-agents`, `claude -p` with stream-json) and Atrium's approval gate. This spike finds out, before the implementation tasks start, whether that loop works and what must change (M2S1-16 does the changes).

## Read first
- Contract `docs/contracts/m2-stage1.md`: §1, §4 S1 (presets) and the D-218 floor, §6 (move-in), §8 "M2S1-01 must" and "M2S1-16".
- `docs/contracts/m1-policy-rev4.md` §1–§3 (outcomes, settings) and D-218 (a directory change always asks).
- The Claude adapter: `crates/atrium-agents/src/claude/**` (how it launches `claude`, stream-json in/out, how tool permission requests reach the gate), and `crates/atrium-core/src/policy/` entry points (`evaluate`), `crates/atrium-daemon` session wiring.
- `docs/agents/drivers/Rodrigo.md` and `CLAUDE.md` (how the orchestrator works today: `Agent` subagents, `run_in_background` Bash, notifications).

## What to find out (contract §8, M2S1-01 must 1–2)
1. **Background completions to an idle session.** In a real `claude -p --input-format stream-json --output-format stream-json` session (the way the adapter runs it), the orchestrator starts an `Agent` subagent with `run_in_background: true` and a `Bash` command with `run_in_background: true`, then ends its turn. Does the completion notification reach the session **while it is idle** (a new turn/event on stdout without new user input)? Or only on the next user message? Measure both, record the exact stream-json events (redacted), the CLI version, and the latency.
2. **Subagent calls and the gate.** When an `Agent` subagent (inside the session) runs `Bash`/`Edit`/`Write`, how does the call reach Atrium's gate (the same permission path as the parent's calls, a different one, or none)? Which `tool_use` ids/parent ids identify it? Then run a short scripted set of subagent calls through **Atrium's real gate** (daemon + Claude adapter, or the adapter with the core gate in-process) under the current settings that correspond to the contract's Normal, Trusted and FullAccess (S1 is not implemented yet: say exactly which rev 4 setting you used as the stand-in for each preset) and record the verdicts.
3. **Asks per hour.** Replay the Bash commands of real orchestrator sessions on this machine (`~/.claude/projects/-home-rodrigo-atrium/*.jsonl`: the `Bash` tool_use inputs with their timestamps and cwd) through `atrium-core`'s policy evaluation (a spike binary under `spikes/m2s1-orchestrator/`), with the S1 stand-ins and D-218, and report: asks per hour (median and p90 over sessions), the share caused by D-218 directory changes, by Unread lines, and by each other reason; and the top command shapes that ask. **Report only aggregates and command shapes (first word, flags, redacted paths) — never full command lines, file contents, secrets, emails or tokens.**
4. **Verdict and change list.** "go" or "no-go" for the move-in's orchestrator thread, with the evidence; and every change needed (adapter, gate, daemon, app, docs/agents workflow, D-218 friction) with exact paths, so the orchestrator can assign them to M2S1-16 or file a CR.

## Owned paths
`spikes/m2s1-orchestrator/**` (scripts, a small Rust example or crate *outside* the workspace members unless it only needs a `[[example]]`-free path; keep it out of `cargo test --workspace`), and the report `docs/spikes/M2S1-01-orchestrator.md` (with `## Verdict` first). Nothing else: no production code changes (those are M2S1-16's).

## Rules
- `docs/agents/README.md` (no test data in shell heredocs; use the file tools).
- Real `claude` runs cost real usage: that is fine (the driver wants it used), but keep sessions small and use `--model sonnet` for the inner test sessions unless a question needs Opus. Run inner sessions in a scratch directory under `/home/rodrigo/.t-spike01/` (not in the repo, not in the real home folders), with `ATRIUM_HOME` pointing into it for any daemon you start. Never run anything that writes outside the scratch dir or the worktree, and never with `--dangerously-skip-permissions` for inner sessions that run tools against real paths.
- Toolchain 1.99.1 pinned; `CARGO_TARGET_DIR=/home/rodrigo/.t-spike01/target CARGO_BUILD_JOBS=8`.
- Commit on your branch (`M2S1-01: …`); never push or merge. Stop every process you start. Finish with the report and a ≤ 20-line summary (verdict, the three answers, the change list count).
