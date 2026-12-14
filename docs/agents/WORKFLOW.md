# Working in parallel

Pedro (`PedroI1S`) and rodrigo (`Rodrigo-Rodrigueez`) work on Atrium **at the same time**, each with their own orchestrator on their own machine. There is no baton (D-P001). GitHub holds the live state: **an issue says who does a task, a pull request brings it into `dev`, and CI checks it on Linux and macOS.**

## The four rules

1. **One task, one issue, one owner.** The assignee is the only person, with their workers, who changes the paths the issue lists.
2. **Everything reaches `dev` through a pull request**, documentation included. Nobody pushes to `dev` or `main`.
3. **The author merges their own pull request** when CI is green on both systems and the last review is "approve" with no open findings (the task gate, D-120).
4. **The other person's approval is needed** for the rules of work, `PLAN.md` and CI. A contract needs only its author (D-P008). **Pedro's approval is needed** for any security or approval default (D-013).

## Starting a session

```sh
git fetch origin
gh issue list --assignee @me
gh pr list
```

Then the orchestrator reads:
1. its person's config in `docs/agents/drivers/` (see `CLAUDE.md`);
2. the issues assigned to that person, with their last comments;
3. new files in `docs/agents/decisions/`, and open issues labelled `contract`.

## Taking a task

- Stage tasks are already assigned. An unassigned task is free: **assign yourself before you start**. If you both want it, whoever is assigned has it.
- A task with the label `blocked` waits for the issues it names. When the last one closes, its owner removes the label.
- **The go comes from the task's owner.** An orchestrator never starts a task (brief, workers) without its own person's explicit go for it. An assignment is not a go.
- To hand a task over, comment where it stands, push the branch, and change the assignee.

## From issue to `dev`

1. **Branch** from the latest `origin/dev`: `agent/<model>/<task-id>` for a worker's branch, `<person>/<topic>` for anything else. Worktrees stay in `../atrium-wt/<task-id>`.
2. **Brief, work and review** as in PLAN §8.4. The brief, the handoff note and the reviews are committed on the task's branch, so they arrive with the code.
3. **Open a draft pull request** into `dev` early, with `Closes #<issue>`. CI starts running on it.
4. **Mark it ready** when the work is finished, and name the review file that approves it.
5. **Merge** with a merge commit (reviews refer to commit ids), then delete the branch and the worktree.

Workers still never push, open pull requests or merge. Their orchestrator does.

### What CI checks

`.github/workflows/ci.yml` runs the Definition of Done on Linux and macOS: format, clippy, the protocol check, Rust tests, frontend types, tests and build, and the script tests. A pull request that changes only documentation skips the build.

CI does **not** open windows or run benchmarks, and no real agent runs there. Those stay on a person's machine, and the result goes in the pull request. If a check can only run on the other system's desktop, ask for it in the pull request and assign the other person.

**If `dev` turns red, fixing it comes before everything else.** The author of the last merge fixes or reverts it.

## Staying out of each other's way

- **Paths:** two open tasks never own the same path. For M2 stage 1 the owners are in `docs/contracts/m2-stage1.md` §2. If a fix needs a path that another open task owns, ask for it in that task's issue.
- **Lock files and generated files** (`Cargo.lock`, `pnpm-lock.yaml`, `protocol.ts`): on a conflict, take `dev`'s version and generate it again. Never merge them by hand.
- **Contracts:** open an issue labelled `contract` that says what changes, why, and which tasks it affects. The change is its own pull request, and its author merges it like any other (rule 3). Ask the other person for a review so that they see it, but don't wait for it. It merges before the code that needs it.
- **Security:** this repository is public, and so are its issues. **Never describe an unfixed vulnerability of a released version in an issue or a pull request.** Tell the other person directly.

## Who decides what

| Decision | Who |
|---|---|
| How a task is done, within its contract | Its owner |
| Contracts | Their author (D-P008) |
| `PLAN.md`, these rules, CI | Either proposes, the other approves |
| Security and approval defaults, privacy defaults | Pedro (D-013) |
| Exceptions to the task gate | The task's owner, as a recorded decision |
| A milestone or stage gate, which moves `main` | Either signs off, once every issue of the stage is closed |

A person can let their orchestrator decide for them on their own tasks. That never covers the rows where someone else decides.

## Recording decisions

Each decision is **one new file** in `docs/agents/decisions/`, so that two people never edit the same one:

- `D-P<nnn>-<slug>.md` for Pedro's, `D-R<nnn>-<slug>.md` for rodrigo's, each with its own count.
- It starts with a title, the date and who decided. Then what was decided and why.
- It arrives in the pull request it belongs to.

Contract change requests no longer get a `CR` number: the issue's number is enough.

## What became history

These files are kept for their references and get no new entries:

| File | Replaced by |
|---|---|
| `status.md` | Issues and pull requests |
| `decisions.md` (D-001 to D-256) | `decisions/` |
| `change-requests.md` (CR-01 to CR-39) | Issues labelled `contract` |
| `sessions/` | A comment on each issue you leave open |
| `DRIVER.md`, `HANDOFF.md`, `scripts/handoff` | This file |

"The driver" in an older document means **the task's owner**. Branches that were in progress on 2026-12-14 may still add their entries to the old files when they merge.

## Ending a session

1. No workers left running (Claude subagents, `codex exec`, `agy -p`), or their work is committed and pushed on its branch.
2. Each open task of yours has a comment on its issue: what is done, what is not, and the exact next step. Someone else must be able to continue from the branch and that comment.
3. Raw transcripts are archived locally (PLAN §8.7). Nothing important lives only on one machine.

## After upgrading `agy`

The worker policy depends on `agy` enforcing hook `deny` under `--dangerously-skip-permissions` (D-002). After an upgrade, `scripts/doctor` warns about it. Re-run the M0-00-style hook check (a scratch worktree via `scripts/agent-run`: one allowed command, one write to `.agents/` that must be denied) before dispatching `agy` workers, and update the tested version in `scripts/doctor`.
