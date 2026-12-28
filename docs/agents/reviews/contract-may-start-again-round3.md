# contract-may-start-again review, round 3 (Sonnet)

Reviewed by a Claude Sonnet subagent, the exception to the pairing rule that D-P016 allows while `agy` has no quota.

## Verdict

**approve**

## Findings

None.

## Already on dev

This one is in neither earlier round's list.

- **A held queued run can be asked again without a `wake`.**
  - **Where:** `docs/contracts/m2-stage1.md:430` and `crates/atrium-checks/src/lib.rs:87`.
  - **Case:** `Hold` excludes only the pair of run and slot (`held` in `origin/dev:crates/atrium-checks/src/runner.rs:323` and `:408`). With `runner_slots = 2`, a run held on slot 0 is scheduled straight onto a free slot 1, so `may_start` is asked again and can answer `Start` with no `wake`. The text says `Hold` keeps a queued run queued until `wake`. `dev` already said this.
  - **Fix:** say that `Hold` keeps the run off that slot until `wake`.

## Checked and fine

- **Rounds 1 and 2:** all seven findings are fixed, with no new contradiction. §3.5 now says "queued run", the texts say "check process", and `protocol.ts` matches `checks.rs`.
- **Against the issue 69 runner:** the following match the texts.
  - Which pauses count, including one during `may_start`.
  - Which processes are asked about again (checks and `prepare`, not fingerprints).
  - `Hold` and `Reject` before and during `Running`.
  - The slot, and the process record being cleared on `Hold` or `Reject`.
  - Cancel and `shutdown`.
  - The skipped closing fingerprint, and a failed spawn with `Unverified` cleanup counting as started.
- **Rest of the contract and `dev` comments:** S2, S8, S13, `StartDecision`, `Runner::wake` and `ProcessRecorder::start` show no new contradiction.
- **Draining and stopping:** the sentences agree with `Phase`, with `SIGTERM` and `WhenIdle` in `m1.md` and the replacement text, and with S13.
- **Deadlock and other promises:** none found. Lifting a block, the store becoming writable, cancel and `shutdown` need neither the held run nor its slot. Removal refuses instead of waiting.
- **English:** plain and short enough.
- I changed no files and ran no build or tests.
