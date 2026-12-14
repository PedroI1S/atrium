# D-P001: Pedro and rodrigo work in parallel; the baton is retired

**2026-12-14, decided by Pedro** (project owner). It replaces the turn-taking of PLAN §8.9 and the push policy of D-005 and D-007. The rules are in [`WORKFLOW.md`](../WORKFLOW.md).

- **Issues, pull requests and CI** replace `DRIVER.md`, `scripts/handoff` and the status board. `dev` and `main` accept changes only through pull requests that pass CI on Linux and macOS.
- **Merging:** the author merges their own work after CI and a cross-provider review with no open findings. The other person approves contracts and the rules of work. Pedro approves security and approval defaults (D-013, unchanged).
- **Division of M2 stage 1, by area:**
  - **Pedro:** M2S1-06 (policy), 10, 11 and 12 (interface), 15 (`atrium.toml`, install, demo), 17 (thinking), 18 (macOS daemon identity) and its demonstration.
  - **rodrigo:** M2S1-02 (git), 03 (checks), 04 (terminals), 07a and 07b (daemon), 09 (client), 13b (adversarial suite) and 14 (performance).
  - **M2S1-16** (follow-ups of the orchestrator spike) is not assigned yet: it needs 17 merged and its paths named.
- **Unchanged:** the task gate (D-120), workers only write (D-123, with D-211 on rodrigo's machine), and the explicit go before a task starts. The go now comes from the task's owner. This decision gives no go for any task.

**Why now:** stage 1's contract gives every path exactly one owner, and the remaining tasks split along those lines. What was missing was a check on the system that the author doesn't have, which CI now gives. Between 2026-11-01 and this decision, 432 of 1,549 commits changed `decisions.md` or `status.md`, so shared files like those had to go before two people could work at once.
