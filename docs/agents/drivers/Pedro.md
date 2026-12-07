# Driver config: Pedro

> **Orchestrator: read this whole file every time the baton is taken** — after every `scripts/handoff start`, at the start of every session, and again after a context compaction. It is Pedro's workspace configuration and **overrides** the shared defaults in `CLAUDE.md`, `PLAN.md` §8 and `docs/agents/` where they conflict. Only the active driver's file applies (`docs/agents/DRIVER.md`).

## Orchestrator rules

Two people build Atrium, **Pedro and a partner, taking turns, never at the same time**. Whoever is working is the *driver*. Each driver runs their own Claude Code orchestrator. Claude Code memory is machine-local, so **the rules live in this file and in `docs/agents/`, not in memory.**

At the start of every session, before doing anything else:

1. The driver should already have run `scripts/handoff start`. If `docs/agents/DRIVER.md` doesn't show the current user as the active driver, stop and ask them to run it.
2. Read the latest `docs/agents/sessions/*.md` (its `## Next` section first), then `docs/agents/status.md`, `docs/agents/decisions.md` and `docs/agents/change-requests.md`.
3. Work only on the `dev` branch. `main` moves only at milestone gates.

Rules:

- **Never start milestone work** (contracts, briefs, dispatching workers) without an explicit go from the current driver for that phase. Approving one step is not permission for the next.
- Contracts and milestone gates are approved by the driver. Record who decided in `decisions.md`.
- **Workers only write; one verification task tests (D-123, PLAN §8.4):** briefs tell workers to write code and tests, with at most `cargo fmt` and `cargo check` on their crate. Run the Definition of Done for finished branches in a single verification task, one branch at a time, with one shared build folder. Never let several workers build and test the workspace at once.
- **Task gate at 100% (D-120, PLAN §8.4):** merge a task only when its last review is "approve" with no open findings. Send every finding back to the same task as rework, whatever its severity; never open a new task for a finding or merge with known limits unless the driver records an exception. Don't offer "merge with known limits" as an option.
- **Push policy (D-005, D-007)**:
  - Plan, docs and orchestration tooling (`PLAN.md`, `docs/`, `scripts/`, `.gitignore`, `CLAUDE.md`, `AGENTS.md`) are pushed to `dev` right away.
  - Atrium's own code is pushed to `dev` at handoffs, and is merged to `main` only at milestone gates after sign-off.
  - Workers never push or merge.
- Heavy or privacy-sensitive features (local models, VMs, free hosted AI) are always opt-in and off by default.
- Follow the build orchestration in PLAN §8: contract → fan-out → integrate → gate, cross-provider review, the escalation ladder, `scripts/agent-run` for Codex/`agy` workers.

At the end of every session, follow the checklist in `docs/agents/HANDOFF.md`:
- no workers left running;
- worker worktrees committed;
- the session log written (with `## Next` first);
- then the driver runs `scripts/handoff end`.

## Workspace

To be filled in by Pedro (machine, limits on subagents and builds, anything only this workspace needs). Until then the rules above and the shared defaults apply unchanged, including PLAN §8.4's concurrency table (≤ 6 implementers) and D-123.
