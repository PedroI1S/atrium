# issue103-check-cancel-waits review, round 1 (Sonnet)

Reviewed by a Claude Sonnet subagent, the exception to the pairing rule that D-P016 allows while `agy` has no quota.

## Verdict

**approve**

## Findings

None.

## Already on dev

Nothing to report as a finding. The waits for `intent`, `clear`, `unverified` and `updated` still ignore a cancel. The issue doesn't name them, this change doesn't make them worse, and the handoff lists them under "Not covered".

## Checked and fine

All of this is by reading the code. I ran nothing, so "fails without its fix" is reasoned, not observed.

- **`confirm`** (`crates/atrium-checks/src/runner.rs:756-816`):
  - A cancel drops `confirm`, then signals the group, waits the grace, runs `terminate`, and only then calls `clear` or `unverified`.
  - In the store on `dev`, `confirm` is a plain `UPDATE` queued ahead of the later `clear`, so a late one can't revive a row.
  - Every crash point leaves a row with no identity, a row with one, or no row. S13 covers each.
  - If the store's write queue is full, a dropped `confirm` may never be sent. That leaves the row without an identity, a known S13 state that the timeout path on `dev` can already produce.
- **Dropping `fingerprint`:**
  - `atrium-git`'s `operation` cancels its own task on drop, and that task finishes the cleanup. §3.5 allows this.
  - I read `Sink::fingerprint` on `origin/agent/astra/M2S1-07a-daemon-workspaces`. It only reads before calling git, and it finds its run by the polling task, which is unchanged.
  - A consequence: `shutdown` can now return while that git is still being stopped. The issue asks for the wait to end, and the handoff records this as a request to #64.
- **Outcomes:** `Cancelled` or `Superseded` from the opening wait. A closing wait that is cut keeps the checks' result, with `changed_during_run: None`.
- **Requeue after a pause:**
  - The check of `pauses` and the move back to the queue happen under one lock, so cancel, supersede and `shutdown` see the run either active or queued.
  - `active` and `starting` are each freed once, and a `held` entry is still cleared by `wake`.
  - A run goes round again only after a new pause, so it can't loop on its own.
  - `row` is still untouched and `Queued` when it goes back.
  - `requeue` does what the two copies it replaced did.
- **Locks:** none is held across an await. `requeue` drops the guard before `notify_waiters` and `schedule`, so there is no re-entrant lock.
- **Tests:**
  - The three new tests each target their fix and wait on events. The pause test's "not reported yet" check is sound on the current-thread test runtime.
  - Both changed expectations are right. A run cancelled or rejected before `updated(Running)` never started, so its checks are `Skipped` and no second fingerprint is taken.
- **Handoff:** its claims agree with the code, including the two about comments and behaviour on the #64 branch.
