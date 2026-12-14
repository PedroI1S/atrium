# D-P009: Pedro's tasks start without Pedro's go

**2026-12-14, decided by Pedro**, for Pedro's own tasks only. It changes `docs/agents/drivers/Pedro.md`, which overrides the shared defaults on Pedro's workspace.

- **Rule:** Pedro's orchestrator may start a task (brief, workers) without asking first, when its issue is labelled `task`, is already assigned to Pedro, names its owned paths, isn't labelled `blocked`, and shares no owned path with another open task. The orchestrator never assigns an issue to Pedro in order to start it.
- **Replaces, for Pedro's tasks:** "the explicit go before a task starts", which D-P001 kept, and the matching lines in `WORKFLOW.md` and `CLAUDE.md`. Their text doesn't change, because it still holds for rodrigo's tasks.
- **Still needs Pedro's OK first:** security-sensitive tasks and Astra launches (PLAN §8.7).
- **Still decided as in `WORKFLOW.md`, "Who decides what":** contracts, `PLAN.md`, the rules of work and CI; security and approval defaults (D-013) and privacy defaults; exceptions to the task gate (D-120); milestone and stage gates, which Pedro or rodrigo signs off.
- **Unchanged:** the task gate, the limits on parallel work (PLAN §8.4), and that nobody pushes to `dev` or `main`.

**Why:** Pedro now runs the work through agents and workflows, and doesn't want each task to wait for a go.
