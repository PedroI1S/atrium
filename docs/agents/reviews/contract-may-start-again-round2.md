# contract-may-start-again review, round 2 (Sonnet)

Reviewed by a Claude Sonnet subagent, the exception to the pairing rule that D-P016 allows while `agy` has no quota.

## Verdict

**request changes**

## Findings

1. **"The next process" is wider than what the runner does**
   - **Where:** `docs/contracts/m2-stage1.md:417` and `crates/atrium-checks/src/lib.rs:122`. The same loose word is in "started no process" at `m2-stage1.md:418` and `:1093`, `lib.rs:126-127`, `crates/atrium-protocol/src/checks.rs:94` and `bindings/protocol.ts:221`.
   - **Case:** the issue 69 runner asks `may_start` again only in `check()`, before a check's (or `prepare`'s) process. Both fingerprints run git processes, which S13 records, and neither asks.
     - Run B is in its last check when run A's `updated` fails. B finishes the check and then runs the closing `fingerprint`, while the runner is still paused and without asking `may_start`.
     - A run whose `Start` was asked for before a pause also runs the opening `fingerprint` without being asked again.
     - By the text, both are "the next process of a run". Likewise, a run that ran the opening fingerprint did start a process, yet "No fingerprint (after) if the run started no process" means no check process.
   - **Fix:** say "before the next check process of a run (`prepare` included)" in both texts. Say "started no check process" in the other places, and regenerate `protocol.ts`.

2. **§3.5 still says, without limit, that `Hold` keeps the run queued**
   - **Where:** `docs/contracts/m2-stage1.md:429`: "`Hold` keeps the run queued until `wake`."
   - **Case:** two lines below (`:431`), `Hold` keeps a running run running. Round 1's finding 3 fixed this in the `StartDecision` doc (`lib.rs:87`, "keeps a queued run queued"), but the contract's own sentence was not changed, so the two texts differ.
   - **Fix:** "`Hold` keeps a queued run queued until `wake`."

## Already on dev

These are not in round 1's list, which is now issue #104.
- `crates/atrium-protocol/src/checks.rs:94`: `changed_during_run` is also `None` for a run that started a check and ended `Interrupted`, since there is no closing fingerprint and neither fingerprint failed. The comment does not say so, before or after this change.

## Checked and fine

- **Round 1:**
  - Finding 1 (draining versus stopping), finding 2 ("asked for before it"), finding 4 (slot, record, cancel and `shutdown` in `lib.rs`) and finding 5 (the S2 heading) are fixed, with no new contradiction.
  - Finding 3 is fixed in `lib.rs`; see finding 2 above for the contract.
- **Against the runner:** these match `runner.rs` on the issue 69 branch:
  - which pauses count, including one during `may_start`;
  - `Hold` and `Reject` before and during `Running`;
  - the slot and the cleared process record;
  - cancel and `shutdown`;
  - `changed_during_run`, including a failed spawn with `Unverified` cleanup.
- **Draining and stopping:** the new sentences agree with `Phase`, with `SIGTERM` and `WhenIdle` in `m1.md:177` and `m2-stage1.md:885`, and with S13 at `:793`.
- **Deadlock:** none found. Lifting a block, the store becoming writable, cancel and `shutdown` need neither the held run nor its slot. Root and worktree removal answer `Busy` or `Blocked` instead of waiting.
- **Other promises:** S8 (one run per slot, resize), S12, S14 and S15 still hold.
- I ran no build or tests and changed no files.
