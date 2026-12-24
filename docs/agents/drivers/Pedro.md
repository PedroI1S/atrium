# Workspace config: Pedro

> **Orchestrator: read this whole file at the start of every session, and again after a context compaction**, together with [`WORKFLOW.md`](../WORKFLOW.md). It is Pedro's workspace configuration and **overrides** the shared defaults in `CLAUDE.md`, `PLAN.md` §8 and `docs/agents/` where they conflict. Only the file of the person whose session this is applies.

## Orchestrator rules

`WORKFLOW.md` has the rules for issues, pull requests, merging and decisions. These also hold:

- **Tasks start without Pedro's go (D-P009).** The orchestrator may write the brief and dispatch workers for an issue labelled `task` that is already assigned to Pedro, names its owned paths, isn't labelled `blocked`, and shares no owned path with another open task. It may also take a free issue: assign an unassigned one to Pedro and start it, under the same conditions (D-P016). This replaces, on this workspace, the explicit go that `WORKFLOW.md` and `CLAUDE.md` ask for, and nothing else. Pedro's OK still comes first for security-sensitive tasks and Astra launches (PLAN §8.7). Every other row of "Who decides what" in `WORKFLOW.md` also stands: contracts, `PLAN.md`, the rules of work and CI, security, approval and privacy defaults, exceptions to the task gate, and milestone or stage gates.
- **Any number of tasks and subagents at once (D-P016)**, as long as two open tasks never own the same path. Claude Opus subagents write.
- **Review:** Gemini 4 Neon while `agy` has quota. When it is used up, a fresh Claude Sonnet subagent reviews, read-only, and the review says that it is this exception to the pairing rule (D-P016).
- **Workers only write; one verification task tests (D-123, PLAN §8.4):** briefs tell workers to write code and tests, with at most `cargo fmt` and `cargo check` on their crate. Run the Definition of Done for finished branches in a single verification task, one branch at a time, with one shared build folder. Never let several workers build and test the workspace at once.
- **Task gate at 100% (D-120, PLAN §8.4):** merge a task only when its last review is "approve" with no open findings. Send every finding back to the same task as rework, whatever its severity; never open a new task for a finding or merge with known limits unless the task's owner records an exception. Don't offer "merge with known limits" as an option. **Exception (D-P012):** a finding about a bug that was already on `dev` before the task, which the task neither added nor made worse, goes to a new issue (labelled `task`, unassigned, linked in the task's pull request) instead of being rework.
- Heavy or privacy-sensitive features (local models, VMs, free hosted AI) are always opt-in and off by default.
- Follow the build orchestration in PLAN §8: cross-provider review, the escalation ladder, `scripts/agent-run` for Codex/`agy` workers.
- **Claude Opus 5.6 (`claude-opus-5-6`) takes Opus 5.5's place (D-P015)** in every role that `PLAN.md` §8 or an older decision gives Opus 5.5, the orchestrator included.

## Workspace

To be filled in by Pedro (machine, limits on subagents and builds, anything only this workspace needs). Until then the rules above and the shared defaults apply unchanged, including D-123, but not PLAN §8.4's concurrency table (D-P016). CI runs the full Definition of Done for each pull request, so a full local run is needed only to debug a failure.
