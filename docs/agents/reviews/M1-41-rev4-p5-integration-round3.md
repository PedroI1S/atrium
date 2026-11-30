# M1-41-rev4-p5-integration (P5): review round 3

Reviewer: Codex GPT-6.1 Sol `high`, read-only, on rodrigo's machine (writer: Opus 5.5, D-178, D-179). **D-155 count (D-175): 12 → 17 → 10, a fall.**

## Verdict

**Request changes — 10 confirmed findings.** Reviewed HEAD `1d0a509` against `dev...HEAD`, using the current contract, decisions, briefs and reviews from `dev`. No files were modified and no tests were run.

The restore recovers the payload readings behind R2-2 and R2-3, but loses rev 4 operand/provenance hooks and filesystem information used by command-specific hard denies. D-120’s approval condition is not met.

## Findings

1. **High — restored brace expansion can panic.**  
   File: [words.rs:532](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs:532).

   Failing case: `echo {-9223372036854775808..-9223372036854775808}` with the normal budget. `brace_sequence` parses `i64::MIN`, then evaluates `-v`, which overflows in debug builds. `{a..a..9223372036854775807}` also overflows the unchecked addition at line 500. P1’s retained brace helper uses `i128` and avoids these failures.

   **Fix:** retain the safe arithmetic through the P1 brace hook, or make the narrowly scoped arithmetic correction while preserving the restored bounds. Add both cases through `SessionGate`. R2-1’s non-ASCII failures are fixed, but its “no panic on any input” requirement remains open.

2. **Medium — the restore loses §11 item 9’s non-path operand exclusion.**  
   File: [words.rs:639](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs:639).

   Failing case, `cwd = home`: `grep .npmrc README.md`. The restored `raw_words_of` makes `.npmrc` a path use; it resolves to `~/.npmrc` and produces `credential-read`. The contract explicitly requires this line to stop being blocked. The existing evaluator test at `evaluate/tests.rs:407` already expects Allow.

   Round 2’s `check_reading_operands` contained this rev 4 hook; marking that function simply “replaced” lost it.

   **Fix:** preserve normative operand roles in the integration with restored matching, including pattern, text, ref and archive-member exclusions.

3. **Medium — quoted wildcard bytes are interpreted as globs again.**  
   File: [deny.rs:992](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:992).

   Failing case: create an ordinary literal file `home/.npmr?`, then run `cat '.npmr?'` from home. P2 correctly treats the name literally, but the restored pass sees `?` in the cooked word and matches the `~/.npmrc` probe, producing HardDeny. No raw credential spelling is present.

   This loses round 2’s `quoted_literal_words` hook and violates §3’s provenance rule and §5’s literal-path handling.

   **Fix:** retain provenance-aware eligibility for glob probes. Add this case alongside §10 row 9; the existing row’s `proj/key*` spelling does not expose the probe regression.

4. **High — lexical-only matching loses filesystem-based recursive-delete hard denies.**  
   Files: [deny.rs:117](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:117), [deny.rs:899](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:899).

   Failing fixture: `cwd = home/proj`, with `proj/link → /outside/work`, and an ordinary `/outside/work/subdir`. Run `rm -rf link/subdir`.

   The restored pass checks only `home/proj/link/subdir`, which is lexically inside cwd. P2 resolves the outside destination but does not implement `recursive-delete-outside-cwd`. Consequently FullAccess and an unscoped Any rule allow it. `dev` supplies the filesystem resolution to `target_paths` and hard-denies it.

   **Fix:** feed established canonical operand targets into command-specific hard-deny checks. P2’s credential checks do not replace this use of `aligned`/`all_paths`. Writer choice **(b)** is therefore not correct.

5. **High — a discovery cap can hide a protected tree alias without making its reads Unread.**  
   File: [sensitive.rs:2754](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/paths/sensitive.rs:2754).

   Failing fixture: a case-sensitive home containing more than 16,384 entries, no lowercase `.ssh`, and `.SSH → /vault`, where `/vault/key` is a single-linked ordinary file. Check `Read /vault/key` in Home.

   The capped listing is discarded; discovery continues only with configured `.ssh`. Its absence creates no gap. The remaining `HardLinks` gap does not apply to `/vault/key`, so Home allows it. The omitted spelling could name a protected tree or symlink target, not merely a hard-linked file. D-145 requires uncertainty about an unidentified root to remain represented.

   **Fix:** establish listed-fold root spellings without relying on a discarded capped listing, or retain a suitable root-discovery gap. The fix must also preserve ordinary writes beneath huge ancestors.

6. **Medium — two equal identities do not prove directory-wide case folding.**  
   File: [sensitive.rs:2826](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/paths/sensitive.rs:2826).

   Failing fixture on a case-sensitive filesystem:

   - `.npmrc` and `.Npmrc` are hard links to file A.
   - `.NPMRC` and `leak` are hard links to distinct file B.

   `same_entry_spelling` treats the first pair as proof of case folding and skips discovering `.NPMRC`. Reading `leak` becomes a multiply-linked-file Ask instead of the required identity HardDeny.

   **Fix:** do not infer filesystem comparison semantics from this identity pair. Writer choice **(d)** is unsound even before considering whether ASCII folding implies the listed Unicode folds.

7. **Low — the exhausted-rule fallback loses scope precedence.**  
   File: [evaluate.rs:1822](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:1822).

   Failing case using the existing fallback-test setup: context `cat x`; rules stored as `[global Deny cat, thread Deny cat]`; exhausted first reserve and sufficient second reserve. The helper returns the global rule’s ID because it examines rules in storage order. `dev` and §1 require the thread rule to win.

   **Fix:** preserve Thread → Home → Global ordering in fallback evaluation. The current test uses two global rules and cannot detect this. Writer choice **(c)** does not justify discarding precedence.

8. **Medium — the supplementary `key=value` pass retains cwd after `eval`.**  
   File: [evaluate.rs:782](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:782).

   Failing case, with `home/proj` present:  
   `eval 'cd proj && true' && dd if=.npmrc of=out`

   P2 correctly invalidates cwd after `eval`, but `resolve_kv_hard_deny_aliases` maintains a separate tracker that changes only for `cd`. It resolves `.npmrc` against home and promotes a false HardDeny. The restored raw analysis follows the successful `&&` chain into `proj`; the expected matrix is Ask / Ask / Allow / Allow.

   **Fix:** share P2’s execution/cwd facts, including uncertainty and scopes, instead of independently tracking a flat sequence.

9. **Low — restored allocation charging does not cover vector storage.**  
   File: [deny.rs:1977](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:1977).

   Failing budget case: call `raw_words` on `"x ".repeat(100)` with sufficient compute and a 500-byte allocation budget. It charges 400 allocation bytes and completes, although the 100 `String` slots alone require at least 2,400 bytes, before string buffers. The pushes and buffer growth are uncharged.

   **Fix:** charge vector growth and string buffers before allocation. This contradicts §8 and the handoff’s exhaustive charging claim; deleting `dev_readings.rs` did not finish the charge audit.

10. **Medium — `SessionGate` silently ignores its supplied policy engine.**  
    File: [gate.rs:204](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/gate.rs:204).

    Failing case: construct `SessionGate::new` with a `PolicyEngine` whose `evaluate` always returns Deny. In FullAccess, checking an ordinary `cat README.md` returns Allow: `_policy` is unused and the gate directly calls the rev 4 evaluator.

    This changes the existing injected interface’s behavior; retaining the constructor signature does not preserve that behavior.

    **Fix:** honor the supplied engine while integrating resolver-backed evaluation, or obtain an explicit interface decision rather than silently bypassing it.

**Restore and wiring audit**

The claim about `5c4d154f` is correct: it contains neither K7 positional resolution, K9 parity, ANSI-C word decoding nor globbed-`cd` candidate resolution. Those behaviors were on the unmerged branches. The principal restored bounds remain present.

The function map is functionally incomplete: findings 2 and 3 identify rev 4 hooks that were deleted rather than replaced. MCP/path-like handling, Unknown handling, derived `-c` units and P2’s store-probe exception remain wired.

For writer choice **(a)**, I found no independent failing case: restricting converted P1 units avoids inventing cwd information, while the raw analysis retains joins. The lexical-only choice fails finding 4. Recorded hits are preserved by the output helper when its final allocation charge fails; I found no concrete exhausted-created hit to report.

The P1 amendment, `classify_cd`, read-only operand access, linked-folder expectation and P2 same-shell `builtin` invalidation are justified. The latter does not fix the separate tracker in finding 8. The protected-set changes fail findings 5 and 6.

D-177’s budget constructor leaves `new` with default limits and adds the requested test path. `HOME_READONLY_COMMANDS` and its test-only companion definitions were removed from protocol; no references remain in protocol bindings or app code. Finding 10 concerns the evaluator wiring, not the budget constructor.

**Earlier findings — individual disposition**

“Closed” below means the cited source defect is addressed; execution remains unverified.

| Finding | Disposition |
|---|---|
| R1-1 | Partial: ordinary writes repaired; root discovery still fails finding 5. |
| R1-2 | Closed for the cited missing payload readings. |
| R1-3 | Closed/withdrawn as resolved in review 2. |
| R1-4 | Partial: P2 repaired; supplementary tracker fails finding 8. |
| R1-5 | Closed: file-tool paths remain literal. |
| R1-6 | Closed by D-176’s amendment and lexer change. |
| R1-7 | Closed by corrected expectations and D-176. |
| R1-8 | Closed: `--no-index` reads and virtual fixture corrected. |
| R1-9 | Partial: reserve exists; fallback fails finding 7. |
| R1-10 | Cited source issues removed/fixed; clippy result pending. |
| R1-11 | Closed by D-176/D-177 and fixture relocation. |
| R1-12 | Earlier cited inaccuracies corrected/superseded. |
| O1 | Unverified: round 3 timings unavailable. |
| R2-1 | Partial: non-ASCII slices repaired; arithmetic panic remains, finding 1. |
| R2-2 | Closed for the cited false hits. |
| R2-3 | Closed for the cited missed hard denies. |
| R2-4 | Closed: raw `script` gate removed. |
| R2-5 | Closed: MCP free text excluded. |
| R2-6 | Partial: findings 5 and 6 remain. |
| R2-7 | Closed: exact `git diff --no-index` case addressed. |
| R2-8 | Partial: fallback precedence remains defective. |
| R2-9 | Closed: all three expectation corrections present. |
| R2-10 | Closed: selector-root Home check added. |
| R2-11 | Closed: protocol table removed. |
| R2-12 | Old file removed; replacement charge audit fails finding 9. |
| R2-13 | Cited offending code deleted; clippy result pending. |
| R2-14 | Closed by deleting the payload dedupe implementation. |
| R2-15 | Closed: gate-based budget properties added. |
| R2-16 | Closed: requested integration rows added. |
| R2-17 | Source changes present; timing requirement unverified. |

For the **12 tests cited under R2-2/R2-3**, source tracing confirms the cited inputs again reach the corresponding `dev` readings:

| Test | Restored handling of the cited failure |
|---|---|
| `k3_ordinary_lines_keep_devs_verdict` | `-c` exemption from stdin-code detection. |
| `round_5_major_the_last_command_of_a_chain_and_named_pipe_programs` | `&&` cwd walk and literal substituted basename. |
| `round_6_major_generated_compounds_inside_a_cd_chain` | Compound-aware cwd frames. |
| `round_6_ordinary_lines_keep_devs_verdict` | Substituted basename handling. |
| `round_8_ordinary_lines_keep_devs_verdict` | `sh -c` payload distinguished from stdin code. |
| `finding_7_text_piped_to_a_shell_is_code_however_it_is_spelled` | Substitution outputs, heredocs and decoded payloads. |
| `round_6_item_4_generated_compounds_inside_a_piped_compound` | Compound parsing and piped-text placement. |
| `round_7_item_5_generated_substituted_wrappers` | Wrapper readings, including substituted `env -S`. |
| `round_7_item_6_generated_wrapper_option_forms` | Original ambiguous-option readings. |
| `leftover_wrappers_shells_and_stdin_readers` | Original stdin/payload handling, including `env -S mksh`. |
| `round2_finding2_dev_decoded_payloads_hard_deny_under_full_access` | Restored decoders and wrapper/payload readings. |
| `substituted_words_script_forms_and_xargs` | Old port test deleted; its readings are restored, with overlapping coverage in retained suites and `dev/tests.rs`. |

This confirms the source paths for those previously reported failures, not a passing execution result for the suites.

## Test gaps

- Add regressions for findings 1–10, especially alias discovery after a cap, quoted credential-shaped wildcards, canonical recursive-delete targets and `eval` followed by `key=value` operands.
- Extend the reserve test with mixed scopes. The present test does not exercise precedence.
- Add allocation-accounting tests that include container storage.
- The supplied round 3 verification files were absent at the final check. Workspace results, clippy, demo, Linux/macOS validation and timings therefore remain unverified. O1/R2-17 cannot be closed from source inspection alone.