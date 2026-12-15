# D-P008: a contract change needs only its author

**2026-12-14, decided by Pedro** (project owner). It amends D-P001's merging rule.

- **Rule:** the author of a contract change merges it like any other pull request: CI green on both systems, and a last AI review that approves with no open findings. The other person's approval is no longer needed.
- **Still needs the other person:** `PLAN.md`, the rules of work and CI.
- **Still needs Pedro:** any security or approval default, in a contract or anywhere else (D-013).
- **Seeing it:** the contract issue names the tasks it affects, and the other person is asked for a review so that they see the change. Merging doesn't wait for it.
- **Accepted cost:** a contract says which paths each task owns and what it can rely on, so one person can now change something the other's open task depends on before they have read it.

**Why:** Pedro's understanding of the parallel workflow was that one person approves each change. D-P001 made an exception for contracts, and he chose to drop it, with the recommendation to keep it and the cost above in front of him.
