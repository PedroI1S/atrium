# M1-41-rev4-p5-integration (P5): review round 10

Reviewer: Codex GPT-6.1 Sol `high`, read-only (rodrigo's machine). Writer: Opus 5.5 (D-183, D-184). **D-155 count: 12 → 17 → 10 → 9 → 9 → 8 → 3 → 1 → 2 → 1.**

## Verdict

**Request changes — 1 new finding.** Reviewed `git diff dev...HEAD` at `0ea431c`. No files modified.

Round 9’s two findings are closed: the emitted-class reader follows globset 0.4.21’s parser, and both readers charge range widths before filling them.

## Findings

1. **Medium — the equivalence check accepts unsupported collating-symbol syntax.**

   File: [deny.rs:289](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:289).

   **Failing case:** in an ordinary home without `.npmrc`, under FullAccess:

   ```sh
   cat .npmr[c[']'[..]
   ```

   Dev’s cooked pattern, `.npmr[c[][..]`, requires two characters after `.npmr` and misses the `.npmrc` probe.

   The translation emits `.npmr[]c[[..]`. Globset reads this as one class containing `c`, so the credential probe matches and produces **HardDeny**, instead of Allow.

   `shell_class_set` incorrectly approves equivalence because it treats the inner `[.` as ordinary members. Bash rejects that reading: a read-only shell check confirmed the original does not match `.npmrc`. The evaluator verdict is source-traced.

   This violates D-178’s preserved matching and D-184’s requirement to fall back when equivalence cannot be established.

   **Fix:** reject unsupported `[.` and `[=` constructs alongside `[:`, retaining dev’s reading.

## Test gaps

- Add unit and gate regressions for this case, expecting no translation and FullAccess Allow.
- The generated oracle repeats the simplified shell parser’s assumptions; neither alphabet contains `.` or `=`. Cover collating and equivalence syntax with independently established shell expectations.
- No repository tests ran locally. Round-10 verification had passed fmt and clippy; workspace results and timings were still pending.
