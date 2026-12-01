# M1-41-rev4-p5-integration (P5): review round 7

Reviewer: Codex GPT-6.1 Sol `high`, read-only (rodrigo's machine). Writer: Opus 5.5 (D-183). **D-155 count: 12 → 17 → 10 → 9 → 9 → 8 → 3.**

## Verdict

**Request changes — 3 new findings.** Reviewed `git diff dev...HEAD` at `9ecef7e`. No files were modified.

The eight previously reported cases are fixed. The findings below are additional defects. D-155 count: **12 → 17 → 10 → 9 → 9 → 8 → 3**.

## Findings

1. **Medium — moving a quoted leading hyphen can manufacture class negation.**  
   File: [deny.rs:304](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:304).

   **Failing case:** home contains protected `.npmrc` and ordinary `.npmra`:

   ```sh
   cat .npmr['-'!a]
   ```

   The original class contains literal `-`, `!`, and `a`; it does not select `.npmrc`. Dev’s cooked `[-!a]` likewise misses that probe.

   `mixed_pattern` moves the quoted hyphen last, producing `[!a-]`. Now `!` becomes negation, so the `.npmrc` probe matches and FullAccess falsely HardDenies. The new adjacency check only protects ranges; it does not protect the class’s negation position.

   A read-only Bash pattern check confirmed the original misses `.npmrc` and the rewritten pattern matches. The evaluator verdict is source-traced.

   **Fix:** preserve whether the class is negated when relocating members, or fall back to dev’s reading whenever relocation changes that status. This exceeds D-178’s permitted matching changes.

2. **Low — the mixed-pattern result allocates an uncharged second buffer.**  
   File: [deny.rs:234](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:234).

   **Failing budget case:** use the existing 8,192 unquoted `[` bytes, followed by a quoted `-` and an unquoted `*`, with sufficient compute and **106,546 allocation bytes** on this 64-bit platform.

   The parser charges 106,546 bytes and allocates 106,530 bytes of scratch/output capacity. Then `String::from_utf8_lossy(...).into_owned()` allocates another **16,387-byte** buffer without charging. The helper succeeds despite exceeding its allocation budget.

   The quadratic scan is fixed, but this new accounting omission violates §8.

   **Fix:** consume the output vector with `String::from_utf8`, or charge the additional string allocation and copy before performing them.

3. **Low — occurrence lookup charges only its first traversal.**  
   Files: [deny.rs:181](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:181), [deny.rs:2225](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:2225).

   **Failing budget case:** 512 equal-argv units at the same nesting depth, such as repeated `cat x`.

   Each lookup charges `u.each.len()` for `at_depth.clone().count()`. It then performs `at_depth.nth(k)`, scanning the list again without another charge. Across these occurrences, the second traversals examine **131,328 additional entries** outside the recorded budget.

   **Fix:** index occurrences by depth once, or charge both traversals before lookup. §8 requires scanned bytes to be charged before the work.

## Test gaps

The previous findings’ cited cases are closed:

| Finding | Status |
|---|---|
| R6-1 | Nested/outer occurrence ordering fixed |
| R6-2 | Live double-quoted `$`/backtick recognized |
| R6-3 | Cited range-endpoint case fixed; new negation variant above |
| R6-4 | Quadratic parser fixed; new result-copy omission above |
| R6-5 | Unbounded cwd bucket replaced by bounded indexed storage |
| R6-6 | Name comparisons charged by component bytes |
| R6-7 | Hook deep copies included in charges |
| R5-9 | Full reader set restored |

The binary split loses no assertion: the moved disk-test function is textually identical after accounting for relocated imports. It retains all four tree families, three settings, command shapes, wrappers, seed, and iteration count.

The cold/warm sweeps correctly compare outcomes, exhaustion, and both remaining budgets, including recomputation when cached results are unaffordable. They test charge equivalence at sampled budgets; equally uncharged work in both runs remains invisible. Add regressions for the three findings above.

No repository tests were run locally. The orchestrator’s [round-7 verification log](/home/rodrigo/atrium/.orchestration/logs/p5-verify-r7.txt) remained empty at the final check, so round-7 verification and timing results were unavailable.