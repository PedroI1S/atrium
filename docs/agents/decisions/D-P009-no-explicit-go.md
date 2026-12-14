# D-P009: Pedro's tasks start without his go

**2026-12-14, decided by Pedro**, for his own tasks only. It changes `docs/agents/drivers/Pedro.md`, which overrides the shared defaults on his workspace.

- **Rule:** Pedro's orchestrator may start a task (brief, workers) without asking him first, when its issue is assigned to him, it isn't labelled `blocked`, and no other open task owns its paths.
- **Replaces, for Pedro's tasks:** "the explicit go before a task starts", which D-P001 kept, and the matching lines in `WORKFLOW.md` and `CLAUDE.md`. Their text doesn't change, because it still holds for rodrigo's tasks.
- **Still needs Pedro:** security, approval and privacy defaults (D-013), exceptions to the task gate (D-120), and milestone or stage gates.
- **Unchanged:** the task gate, the limits on parallel work (PLAN §8.4), and that nobody pushes to `dev` or `main`.

**Why:** Pedro now runs the work through agents and workflows, and doesn't want each task to wait for him.
