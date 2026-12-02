# Rev 4 integrated policy review (contract §13 step 5), round 1

Reviewer: Codex GPT-6.1 Sol `high`, read-only, on `dev` at `126b47b` (D-186). Scope: the live policy after P0–P5, against the whole contract and D-136–D-186.

## Verdict

**Request changes.** Four findings at `126b47b`. No files modified. Verdicts below are established by source tracing; reproductions were not executed.

## Findings

1. **High — Recursive targets disappear before rule evaluation.**  
   [recursive.rs:1921](/home/rodrigo/atrium/crates/atrium-core/src/policy/v4/paths/recursive.rs:1921), [recursive.rs:1459](/home/rodrigo/atrium/crates/atrium-core/src/policy/v4/paths/recursive.rs:1459), [rules.rs:956](/home/rodrigo/atrium/crates/atrium-core/src/policy/v4/rules.rs:956).  
   **Contract:** §1 step 3, §2’s Store-hit row, §5, §7’s canonical path scopes.

   Fixture: `home = cwd = /h/u`, ordinary single-linked `.pgpass`, and `proj/key → ../.pgpass`. Run `rg -L x proj` under FullAccess with a global Execute Deny `PathGlob("/h/u/.pgpass")`.

   **Expected:** Deny. **Actual:** Allow. The walk resolves `.pgpass` and preserves its Store hit, but discards its `Target`. Rules receive only `/h/u/proj`, so the Deny misses.

   The same loss lets a Home Allow prefix `["rg"]` scoped to `/h/u/proj` authorize the escaped store read: expected Ask, actual Allow. Filter-selected targets have the same omission.

   **Fix:** carry established traversal targets, with their originating unit/filter, into `RuleEvalContext.targets`.

2. **Medium — Command calls no longer enforce `MAX_USES`.**  
   [command.rs:1096](/home/rodrigo/atrium/crates/atrium-core/src/policy/v4/paths/command.rs:1096), [deny.rs:995](/home/rodrigo/atrium/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:995).  
   **Contract:** §1 step 1 and §8’s unchanged structural limits.

   Fixture: `home = cwd = /h/u`, ordinary file `a`. Command: `"cat " + "a ".repeat(4097)`. Use FullAccess and `SessionGate::with_budget_limits` with ample compute/allocation budgets; structural limits remain unchanged.

   **Expected:** Deny, “too large to check.” **Actual:** Allow. P1 does not enforce the use count; P2 compares candidate operands only with `MAX_PATHS = 16384`. The restored pass detects use overflow, but `analyze_line_kept` discards it. Filesystem-cap Unread outcomes then allow under FullAccess.

   **Fix:** enforce `MAX_USES = 4096` for command uses and retain the structural outcome. Distinguish this from best-effort brace/variant overflow.

3. **Medium — Protected-set construction bypasses the call’s budget.**  
   [gate.rs:233](/home/rodrigo/atrium/crates/atrium-core/src/policy/gate.rs:233), [gate.rs:293](/home/rodrigo/atrium/crates/atrium-core/src/policy/gate.rs:293), [evaluate.rs:2140](/home/rodrigo/atrium/crates/atrium-core/src/policy/v4/evaluate.rs:2140).  
   **Contract:** §8’s single shared budget and charging before work.

   Fixture: `home = cwd = /h/u`; `.ssh` contains 512 ordinary files with distinct 200-byte ASCII names. Check `pwd` in Home, without rules or extra Atrium paths, using the gate’s budget hook with default compute and **100,000 allocation bytes**.

   **Expected:** Exhausted → Ask: copying the directory-entry names alone exceeds that allocation budget. **Actual:** Allow. Discovery receives a separate default budget; the 100,000-byte budget starts afterward and covers the small `pwd` evaluation.

   Exhausted-rule handling also creates two fresh default budgets.

   **Fix:** create the budget before discovery and share it throughout the call. Preserve Deny precedence by evaluating early or reserving capacity from that same budget.

4. **Medium — Unicode file URLs panic and become Deny.**  
   [evaluate.rs:1762](/home/rodrigo/atrium/crates/atrium-core/src/policy/v4/evaluate.rs:1762), [gate.rs:382](/home/rodrigo/atrium/crates/atrium-core/src/policy/gate.rs:382).  
   **Contract:** §1 step 6, §2’s Clear row, §5’s literal-path handling.

   Fixture: `home = cwd = /h/u`, ordinary single-linked `/h/u/aaaé`. Check `WebFetch {"url":"file:///h/u/aaaé"}` under FullAccess without rules.

   **Expected:** Allow. **Actual:** Deny, “internal error while checking.” After removing `file://`, `rest[..9]` splits the UTF-8 encoding of `é`. The gate catches the panic and denies.

   **Fix:** compare ASCII prefixes through byte-safe operations before slicing. Audit the analogous `url[..7]` expression.

## Test gaps

- Add gate regressions for canonical Deny and scoped Allow rules across followed links and filter-selected entries.
- Add command-use boundaries at 4096/4097, including exhaustion and ample-budget cases.
- Make budget tests account for protected-set construction and rule reserves.
- Add Unicode file-URL cases across presets.

The §10 suite does use `SessionGate`. The ledger, restart persistence, adapter notice propagation, and “Always…” suppression showed no additional confirmed defect. Builds and fixture-writing tests were not run during this read-only review.
