# Rev 4 integrated policy review (contract §13 step 5), round 2

Reviewer: Codex GPT-6.1 Sol `high`, read-only, on P5's branch at `00e3186` (round 12 on top of `dev` @ `5b43298`; D-186). **Count: 4 → 3.**

## Verdict

**Request changes.** Three confirmed defects remain at `00e3186`. The four originally cited cases are repaired, but round 12 introduces adjacent failures.

Read-only review; no files modified. Cases below are established by source tracing, not execution.

## Findings

1. **Medium — Followed-link targets are misread as shell-glob matches.**  
   [evaluate.rs:947](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:947), [recursive.rs:1962](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/paths/recursive.rs:1962).  
   **Contract:** §1’s prohibition on hard denies from over-approximation; §5’s followed-link/filter rule; §2 and D-178’s preserved best-effort matching.

   Fixture: `home = cwd = /h/u`; ordinary `.gnupg/secret`; `proj/key → ../.gnupg/secret`; no rules or extra Atrium paths. Under FullAccess:
   ```sh
   rg -L -g '*.txt' x proj*
   ```
   **Expected:** Allow. The excluded link produces Unread under §5.  
   **Actual:** HardDeny (`credential-read`).

   Round 12 exports the followed target as `ExpandedFrom(Operand)`. `command_hooks` treats every such target as a shell expansion of `proj*`, adding `.gnupg/secret` to `WordHook.matches`. Restored `tree_match_hit` then promotes it to HardDeny.

   **Fix:** distinguish traversal targets from shell-glob matches. Keep both for rules, but feed only actual shell expansions into the best-effort glob hook.

2. **Medium — The exhaustion fallback discards an established TooLarge result.**  
   [evaluate.rs:2451](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:2451).  
   **Contract:** §1 step 1, §8, D-148/D-150: TooLarge beats Exhausted.

   Linux fixture: `home = cwd = /h/u`; `.ssh` contains 4,096 ordinary files named with distinct zero-padded 200-byte ASCII names. No rules or extra Atrium paths. Use FullAccess and `with_budget_limits(1_000_000, 1 << 34)`. Command:
   ```text
   "x;".repeat(512) + "x"
   ```
   **Expected:** Deny, “too large to check.”  
   **Actual:** Ask (Exhausted).

   Discovery exhausts the main compute allowance. The fallback receives 62,500 compute units for parsing—enough to detect the 513th unit—but `.ok()` discards `Err(TooLarge(Units))`. The decision procedure receives only Exhausted.

   **Fix:** preserve `TooLarge` from fallback parsing and finalize it through step 1.

3. **Medium — Descriptor duplications incorrectly consume MAX_USES.**  
   [evaluate.rs:572](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:572).  
   **Contract:** §3’s supported descriptor redirects; §8’s unchanged structural caps.

   Fixture: ordinary empty `home = cwd = /h/u`; no rules or extra Atrium paths. Use FullAccess and ample budgets, as in the round-12 boundary test. Command:
   ```text
   "pwd " + "2>&1 ".repeat(4097)
   ```
   **Expected:** Allow. It has no operand paths or file-redirect targets; dev excludes descriptor duplication from uses.  
   **Actual:** Deny, “too large to check.”

   The new counter adds `u.redirects.len()`, including every `ModelRedirect::Dup`.

   **Fix:** count redirects with file targets, excluding descriptor duplication and closure.

## Test gaps

Add `SessionGate` regressions for:

- Globbed recursive roots with a filter-excluded protected link.
- Discovery exhaustion followed by a detected structural overflow.
- MAX_USES boundaries with descriptor duplications and file redirects.

The round-12 tests cover the original reproductions but miss these combinations. No additional concrete defect was confirmed in the approval notice, ledger/restart persistence, rule validation, Settings text, or adapter propagation paths.
