# Atrium

Atrium is a fast, lightweight agent development environment in Rust (Tauri 2 + SolidJS). The plan is in `PLAN.md`, which is the source of truth.

**Worker agents** (you were given a brief in `docs/agents/briefs/`): follow your brief and the worker rules in `docs/agents/README.md`, and ignore the rest of this file.

## Orchestrator sessions

Two people build Atrium, **Pedro and a partner (rodrigo), taking turns, never at the same time**. Whoever is working is the *driver*. Each driver runs their own Claude Code orchestrator on their own machine. Claude Code memory is machine-local, so **the rules live in the repo (`docs/agents/`), not in memory.**

**Each driver's orchestrator rules and workspace limits live in their own file:**

| `driver:` in `docs/agents/DRIVER.md` | Config file |
|---|---|
| `Pedro Mariano` | `docs/agents/drivers/Pedro.md` |
| `rodrigo` | `docs/agents/drivers/Rodrigo.md` |

At the start of every session, before doing anything else:

1. The driver should already have run `scripts/handoff start`. If `docs/agents/DRIVER.md` doesn't show the current user as the active driver, stop and ask them to run it.
2. **Read the active driver's config file above, in full. Do this every time the baton is taken, at the start of every session, and again after a context compaction. Never work from memory of it.** It holds the orchestrator rules (session start, rules, push policy, end-of-session checklist) and that workspace's limits on subagents and builds; it overrides the shared defaults where they conflict. If the file is missing, stop and ask the driver.
3. Then follow that file.
