# D-P012: a bug that was already on `dev` goes to a new issue

**2026-12-15, decided by Pedro**, for Pedro's own tasks only, during M2S1-06's reviews. It changes `docs/agents/drivers/Pedro.md`, which overrides the shared defaults on Pedro's workspace. It is an exception to the task gate (D-120), which Pedro decides.

**The case.** Each review round of a task asks for a last look at the whole branch. Reviewers then also find bugs that were on `dev` before the task, in code it didn't change, like `grep --color` being read as taking the next word. Under D-120 each of those was rework in the task, so a task's review could go on as long as the code base had old bugs left.

Pedro chose "New issues".

- **Rule:** a review finding about a bug that was already on `dev` before the task, and that the task neither added nor made worse, is not rework: the orchestrator opens a new issue for it (labelled `task`, unassigned, with the case and where it was found) and links it in the task's pull request. The task's review covers what the task changed.
- **Still rework:** anything the task added or made worse, its tests, docs and contract text, and a bug in code the task changed for its own requirements.
- **Unchanged:** the rest of the task gate. The last review is "approve" with no open finding in the task's scope, and nothing is merged "with known limits" inside that scope.
- **Public repo:** no released version exists yet; once one does, an unfixed vulnerability in it is not described in an issue (`WORKFLOW.md`).

**Why:** the loop of review rounds on M2S1-06 kept finding old bugs, so the task couldn't finish.
