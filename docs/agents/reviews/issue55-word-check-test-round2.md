# issue55-word-check-test review, round 2 (Sonnet)

Reviewed by a Claude Sonnet subagent, the exception to the pairing rule that D-P016 allows while `agy` has no quota.

## Verdict

**request changes**: 3 findings, all Low. The test logic is sound. The faults are in the handoff, the failure messages and one comment.

## Findings

1. **[Low] The handoff lacks the commands the brief asks for, and the current tests aren't shown on the required roots.**
   - **Where:** `docs/agents/handoffs/issue55-word-check-test.md:51-63`, against `docs/agents/briefs/issue55-word-check-test.md:20`.
   - **Case:** The brief's `## Tests` asks for the commands that run the test on roots of 40, 95 and 140 characters, with 0 and 200 siblings. "To run it" gives only the default command, which runs 40:0 and 140:200. The only record for the other roots is "In round 1 the share test passed on...". That was before the stair check was rewritten and before the second test moved onto `roots()`. So must-hold 1 isn't shown for the current code on 40:200, 95:0, 95:200 or 140:0, and not at all for the second test there.
   - **Fix:** Add the six `ATRIUM_TEST_ROOT=<length>:<siblings>` runs as commands, limited to the two tests. Have them run on the current commit and record the result.

2. **[Low] A failure in the search for the edge doesn't say which line, preset or root failed, and throws away the collected report.**
   - **Where:** `crates/atrium-core/tests/m1_gate_r3_tools.rs:324`, and also `:1781` and `:1788`.
   - **Case:** Take the regression from round 10 finding 2, where the hit is dropped once the check runs out. `w.cmd(&blocked, line, …)` at `:1783` pushes the failures into `w.report`. Then `least_alloc(&home(), line, …)` at `:1785` never gets a hard deny, because the check's share stops growing at 1 MiB. It panics with only `never Hard("credential-read"), whatever the budget`. `finish()` is never reached, so the report is lost. The same text could come from the stair call, the hit call or any of the `n`/`m` edge calls, on either of two unnamed threads.
   - **Fix:** Put `s.label`, the root length, a short name for the line (the lines are too long to print) and `self.report.join("\n")` in the assert message. Add the root length to the messages at `:1781` and `:1788`.

3. **[Low] The `MARGINS` comment gives a wrong figure.**
   - **Where:** `crates/atrium-core/tests/m1_gate_r3_tools.rs:169-170`.
   - **Case:** "an eighth of the whole call (about 0.5 MiB on these lines)". An eighth of the call is 8 MiB / 8 = 1 MiB (`SEARCH_ALLOC`). Nothing in the test or handoff supports 0.5 MiB. The round 1 fix only changed "MB" to "MiB".
   - **Fix:** Say "1 MiB". If the figure means what such a check actually spends on these lines, say that and give a measured number.

## Already on dev

- The two ways a real call can lose a hard deny near the end of the budget (a P2-only later deny, and a D-P011 hit lost while its glob expands) are recorded in the handoff for Pedro. I have nothing to add.

## Checked and fine

- **Round 1 findings:**
  - Finding 1: the handoff now records the real-call cases, and its numbers agree with each other.
  - Finding 2: both tests run on `roots()`, the skip and `compared` are gone, and the counter removes the folder collision.
  - Finding 3: the units are now KiB.
- **Strictness:** All lines, lengths 14 to 28, the 40 values of `m` and the presets are still there. No Ask is accepted where a hard deny is owed, and nothing is skipped. `big/` can have fewer files than on `dev`, but it is filled until the check runs out.
- **Stair bound:** It is sound for correct code on any root. The words take at most an eighth of what is left, capped at 1 MiB, and the Deny reserve is proportional, so the margin over `least` survives both. Both stair figures in the handoff match the formula. That it fails without the shared budget rests on the orchestrator's run on the two default roots and the handoff's measurements. I ran nothing.
- **`least_alloc`:** The loop ends and cannot overflow. Passing the previous edge as `from` holds because each longer line costs more than the 32 KiB step.
- **Isolation and cleanup:** Other tests' folders in `CARGO_TARGET_TMPDIR` move the budget far less than 64 KiB. The siblings are inside the folder that `Tmp` removes.
- **Other tests in the file:** `stays_linear` and `a_big_cwd` don't compare two lines at the edge of the budget, so they don't share this weakness.
