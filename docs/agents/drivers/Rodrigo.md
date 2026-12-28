# Workspace config: Rodrigo

> **Orchestrator: read this whole file at the start of every session, and again after a context compaction**, together with [`WORKFLOW.md`](../WORKFLOW.md). It is Rodrigo's workspace configuration and **overrides** the shared defaults in `CLAUDE.md`, `PLAN.md` §8 and `docs/agents/` where they conflict. Only the file of the person whose session this is applies.

## Short orchestrator sessions

Rodrigo's rule, 2026-12-20. Every call reads the session's whole context again, so a long session uses up the 5-hour and weekly limits. In the 8 days before this rule, about 97% of what the orchestrator read was context it had read before.

- **One session, one task:** an issue, or one stage or review round of a large one. Don't take up the next task in the same session.
- **End at the first good point:** a pull request is merged, a review round is dealt with and pushed, or only another person or a usage limit can move the work on. Don't wait for the context to fill up. If it is compacted, finish the step in hand and end there.
- **Before ending,** follow *Ending a session* in `WORKFLOW.md`. The comment on the issue must be enough to go on from, without this conversation.
- **Then tell Rodrigo** that it is a good point to stop, and give the one line to start the next session with (after `/clear`, or on another machine). Only Rodrigo can start it.
- **If Rodrigo is away** and has already given the go for more work, go on instead of leaving it idle, and end at the first good point after Rodrigo is back.

## Orchestrator rules

`WORKFLOW.md` has the rules for issues, pull requests, merging and decisions. These also hold:

- **Never start a task** (contract, brief, dispatching workers) without an explicit go from Rodrigo for it. Approving one step is not permission for the next.
- **Workers and verification (D-123, relaxed on this workspace by D-211):** see *Workspace → Builds and tests* below. D-123's one-verification-at-a-time rule existed because of the MacBook Air; it does not bind here.
- **Task gate at 100% (D-120, PLAN §8.4):** merge a task only when its last review is "approve" with no open findings. Send every finding back to the same task as rework, whatever its severity; never open a new task for a finding or merge with known limits unless the task's owner records an exception. Don't offer "merge with known limits" as an option.
- Heavy or privacy-sensitive features (local models, VMs, free hosted AI) are always opt-in and off by default.
- Follow the build orchestration in PLAN §8: cross-provider review, the escalation ladder, `scripts/agent-run` for Codex/`agy` workers.

## Workspace (D-211)

### Machine
- **Host:** `DESKTOP-OE85FIL`, Windows with WSL2 (Arch Linux). Repo at `~/atrium` on the Linux ext4 disk (never under `/mnt/c`). Worktrees in `~/atrium-wt/`.
- **CPU:** AMD Ryzen 9 9900X3D, 12 cores / **24 threads**.
- **RAM:** host 94 GB; WSL capped at **72 GB** plus **16 GB swap** (`C:\Users\Rodrigo\.wslconfig`, `autoMemoryReclaim=gradual`).
- **Disk:** ~950 GB free.
- **Agents:** Claude Code (native installer), Codex CLI (ChatGPT login), `agy`. Linux only: macOS-only checks (save panel, macOS benches, live macOS runs) stay with Pedro.

### Subagent limits (override PLAN §8.4's table on this workspace)
The real limit is still human review bandwidth and provider usage limits, not the machine.

| Model | Max parallel here | PLAN §8.4 default |
|---|---|---|
| Orchestrator (Opus 5.5) | 1 | 1 |
| Astra | 2, gates and escalations only | 1 |
| Argon | 4 | 2 |
| Sol 6.1 / Codex | 6 | 3 |
| Sonnet 5.5 / Opus workers | 6 | 3 |
| Hydrogen / Neon | 8 | 4 |
| **Total implementers at once** | **≤ 12** | ≤ 6 |

- Read-only reviewers count toward the total.
- A worker that hits a usage limit is paused, not re-routed (D-065).

### Builds and tests (relaxes D-123 here)
- Workers **may** run `cargo fmt`, `cargo check`, `cargo clippy` and `cargo test` **on their own crate**, and `pnpm typecheck` / `pnpm test` in `app/`.
- Full Definition of Done runs (workspace-wide `cargo test`, Tauri / `pnpm build`, `m1_demo.py`): **at most 3 at once**, each with `CARGO_BUILD_JOBS=8` (3 × 8 = 24 threads). One run alone may use all 24 threads.
- Each worktree keeps its own `target/` (disk is plentiful). Above 3 heavy builds, queue them: memory, not CPU, runs out first (a workspace + Tauri debug build can peak near 10–12 GB).
- Watch `free -g`; if swap use grows past a few GB, drop to 2 heavy builds.

### Machine-specific setup
- **Codex sandbox** (`-s workspace-write`) cannot write `~/.cargo` or the pnpm store. Before dispatching a Codex worker, run on the host, in its worktree: `cargo fetch` (when `Cargo.lock` changed) and `cd app && pnpm install --frozen-lockfile`. With that, `cargo build`/`test` and `pnpm typecheck`/`test` work inside the sandbox (checked 2026-12-07: 383/383 vitest).
- **`agy` 1.5.25**: hook check passed 2026-12-07 (cargo allowed, `.agents/` write and `git push` denied; `scripts/doctor` updated). Re-run it after any `agy` upgrade.
- `.orchestration/` (prompts, logs, verify scripts) is git-ignored and does not travel: rebuild what the session log needs from the log and `docs/agents/reviews/`.
- Remote access: SSH over Tailscale (key-only, user `rodrigo`). WSL shuts down when idle unless `vmIdleTimeout=-1` is set in `.wslconfig`.
