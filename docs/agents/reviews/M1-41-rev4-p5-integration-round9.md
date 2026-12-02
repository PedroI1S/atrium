# M1-41-rev4-p5-integration (P5): review round 9

Reviewer: Codex GPT-6.1 Sol `high`, read-only (rodrigo's machine). Writer: Opus 5.5 (D-183). **D-155 count: 12 → 17 → 10 → 9 → 9 → 8 → 3 → 1 → 2 (a rise: goes to the driver).**

## Verdict

**Request changes — 2 new findings.** Reviewed `git diff dev...HEAD` at `22ff6ae`. No files modified.

Round 8’s repeated-`]` finding is closed. The fixture move preserves assertions and retains large and case-variant ancestor coverage.

## Findings

1. **Medium — the equivalence check misreads globset’s chained ranges.**  
   File: [deny.rs:426](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:426).

   **Failing case:** with an ordinary `.npmra` in home, evaluate under FullAccess:

   ```sh
   cat .npmr[a-b-d']']
   ```

   The shell selects `a`, `b`, `-`, `d`, and `]`, excluding `.npmrc`. Dev’s cooked pattern, `.npmr[a-b-d]]`, also misses the `.npmrc` probe because it requires a trailing literal `]`.

   The rewrite emits `.npmr[]a-b-d]`. Both `class_set` calls consider this equivalent, but globset processes the second hyphen by extending its preceding range to `a-d`. Consequently, the `.npmrc` probe matches and falsely produces **HardDeny**, instead of Allow. This violates D-178.

   Bash confirmed the original excludes `c`; the checked-in globset dependency’s parser confirms the emitted range. The evaluator verdict is source-traced.

   **Fix:** model the emitted class using globset’s actual parsing rules, or reject chained ranges and fall back to dev’s reading.

2. **Low — repeated ranges exceed the equivalence check’s compute charge.**  
   Files: [deny.rs:297](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:297), [deny.rs:421](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:421).

   **Failing budget case:** call `glob_reading` with cooked text:

   ```text
   "[" + "0-z".repeat(100) + "]*?"
   ```

   Mark only the final `?` quoted. On this 64-bit platform, **7,513 compute units and 3,976 allocation bytes** satisfy every charge, and the helper succeeds without marking exhaustion.

   However, its two `class_set` calls alone perform **15,000 range-member writes**, besides validation and other work. The `4 × (length + 128)` precharge therefore undercounts repeated range expansion, violating §8.

   **Fix:** charge each range’s width before filling it, or use a representation whose bounded operations are fully prepaid.

## Test gaps

- The generated test stops at four members; finding 1 needs six. Add the explicit regression and longer chained-range cases.
- Add a tight-budget regression for repeated wide ranges.
- No repository tests ran locally. Round-9 verification currently reports fmt and clippy clean; workspace results and timings remain pending.
