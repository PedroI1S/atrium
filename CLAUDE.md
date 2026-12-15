# Atrium

Atrium is a fast, lightweight agent development environment in Rust (Tauri 2 + SolidJS). The plan is in `PLAN.md`, which is the source of truth.

**Worker agents** (you were given a brief in `docs/agents/briefs/`): follow your brief and the worker rules in `docs/agents/README.md`, and ignore the rest of this file.

## Orchestrator sessions

Two people build Atrium **in parallel: Pedro and rodrigo**, each with their own Claude Code orchestrator on their own machine. Issues say who does what, and everything reaches `dev` through a pull request that passes CI. Claude Code memory is machine-local, so **the rules live in the repo (`docs/agents/`), not in memory.**

Each person's workspace limits and settings live in their own file:

| `git config user.name` | Config file |
|---|---|
| `Pedro Mariano` | `docs/agents/drivers/Pedro.md` |
| `rodrigo` | `docs/agents/drivers/Rodrigo.md` |

At the start of every session, and again after a context compaction, before doing anything else:

1. Run `git config user.name` to see whose session this is. If it matches no row, stop and ask.
2. **Read `docs/agents/WORKFLOW.md` and that person's config file, both in full. Never work from memory of them.** The config file overrides the shared defaults where they conflict.
3. Then follow them. In short:
   - **Start a task only if its issue is assigned to this person and they gave an explicit go for it.**
   - Change only the paths that the issue owns.
   - Never push to `dev` or `main`.
