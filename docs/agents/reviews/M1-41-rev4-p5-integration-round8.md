# M1-41-rev4-p5-integration (P5): review round 8

Reviewer: Codex GPT-6.1 Sol `high`, read-only (rodrigo's machine). Writer: Opus 5.5 (D-183). **D-155 count: 12 → 17 → 10 → 9 → 9 → 8 → 3 → 1.**

## Verdict

**Request changes — 1 new finding.** Reviewed HEAD `e7d9bf4`. No files modified.

The three round-7 cited cases are fixed. The fixture move preserves every assertion, and discovery tests still cover large and case-variant ancestors.

## Findings

1. **Medium — repeated quoted `]` members change the class’s meaning.**  
   File: [deny.rs:349](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:349).

   **Failing case:** configure Atrium’s data directory as `/h/u/vault]a]`, with an ordinary file `/h/u/vaulta`, then evaluate under FullAccess:

   ```sh
   cat /h/u/vault[a']'']']
   ```

   The original class contains `a` and `]`, so it selects the ordinary file. Dev’s cooked pattern, `vault[a]]]`, also misses the protected directory.

   `mixed_pattern` moves **both** quoted closing brackets first, producing `vault[]]a]`. The second `]` closes the class; `a]` becomes a literal suffix. This matches the protected directory’s probe and falsely returns **HardDeny (`atrium-self`)**, instead of Allow. The round-8 guards accept this rewrite, contrary to D-178’s preserved-matching requirement.

   A read-only Bash check confirmed the pattern difference; the evaluator verdict is source-traced.

   **Fix:** fall back to dev’s reading when multiple closing brackets would move, or safely deduplicate them before emitting the class.

## Test gaps

- Add a regression for repeated quoted `]` members, including a protected path containing `]`.
- Large-ancestor coverage remains in `round4_finding5_huge_ancestor_of_home_is_unread_by_d145`; case-variant ancestors remain covered by `round4_f4_fold_variants_of_home_components_are_discovered`.
- No repository tests were run locally. The round-8 verification log was still empty at the final check.