# M1-41-rev4-p5-integration (P5): review round 5

Reviewer: Codex GPT-6.1 Sol `high`, read-only (rodrigo's machine). Writer: Opus 5.5. **D-155 count (D-175): 12 → 17 → 10 → 9 → 9, a stall** (goes to the driver).

## Verdict

**Request changes — 9 new findings.** Reviewed `git diff dev...HEAD` at `f95d301`, using the current contract and decisions on `dev`. No files were modified or tests run locally.

The orchestrator’s Linux run reports **1,133 passed, 1 failed, 0 ignored**, plus **5 clippy errors**. O1/R2-17 remains open: the fuzz test fails its 40-second timing assertion. Comparative timings are still running.

D-155 count: **12 → 17 → 10 → 9 → 9**, a stall.

## Findings

The runtime cases below are confirmed by source tracing, not local execution.

1. **Medium — identical cooked argv still mixes different units’ provenance.**  
   Files: [evaluate.rs:915](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:915), [deny.rs:161](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:161).

   **Failing case:** from home, create ordinary `.npmr?` and `proj/.npmra`, alongside protected `.npmrc`, then run:

   ```sh
   cat '.npmr?'; cd proj && cat .npmr?
   ```

   Both `cat` units have identical cooked argv. `WordHook::merge` combines their Literal and Text provenance into Text. The first unit then matches the home `.npmrc` probe and falsely HardDenies. FullAccess should Allow: neither unit selects that credential.

   **Fix:** associate hooks with individual unit occurrences, retaining their provenance and cwd facts instead of merging by cooked argv.

2. **Medium — escaped class members become range syntax.**  
   File: [evaluate.rs:1033](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:1033).

   **Failing case:** with ordinary `.npmra` beside protected `.npmrc`:

   ```sh
   cat .npmr[a\-z]
   ```

   The class contains literal `a`, `-`, and `z`; P1/P2 preserve that distinction. `word_glob` examines provenance only for `*?[`, returns Text, and restored matching reads cooked `[a-z]` as a range. Its `.npmrc` probe falsely hits.

   **Fix:** preserve provenance throughout bracket classes, including escaped or quoted hyphens and closing brackets. This violates §3 and D-146.

3. **Medium — extracted `key=value` paths discard their quoting.**  
   File: [deny.rs:1820](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:1820).

   **Failing case:** with an ordinary literal `.npmr?` file:

   ```sh
   dd if='.npmr?' of=/dev/null
   ```

   The whole `if=.npmr?` word receives Literal provenance. Its extracted `.npmr?` use has `Src::FromArgv`, however, so `use_hook` returns `whole = false` and `Ctx::check` re-enables textual glob interpretation. The `.npmrc` probe falsely HardDenies; FullAccess should Allow.

   **Fix:** retain the source byte range and provenance of extracted values. The same issue affects quoted attached path-option values.

4. **Medium — `fixed_cwd` treats `$PWD` as cwd-independent.**  
   File: [words.rs:1062](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs:1062).

   **Failing case:** home contains protected `.npmrc` and an ordinary `proj/.npmrc`:

   ```sh
   cd proj && cat $PWD/.npmrc 2>/dev/null
   ```

   Dev’s raw walk resolves `$PWD` in `proj`. The converted P1 unit is still evaluated: conversion changes the redirect’s fd from 2 to 1, so `RawUnits::covers` does not eliminate it. `fixed_cwd` expands `$PWD` using the call’s starting directory, regards the result as absolute, and falsely hits home’s `.npmrc`.

   **Fix:** exclude cwd-dependent expansions such as `$PWD`, `${PWD}`, and `~+` from this pass, or supply established execution-context facts. Becoming absolute after expansion does not establish cwd independence.

5. **Medium — the replacement grep recursion check interprets patterns as flags.**  
   File: [deny.rs:1305](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:1305).

   **Failing fixture:** `~/.ssh/work → ~/vault/work`. From home, run either:

   ```sh
   grep -- -r vault
   grep -e -r vault
   ```

   Neither command recursively reads `vault`: `-r` is a pattern. P3 and dev’s former `engine::search_roots` respect `--` and option values. The replacement scans every argument for recursive spellings, marks the unit as walking, and HardDenies because `vault` holds the linked folder.

   **Fix:** restore dev’s option-aware recursion classification, or use equivalent established P3 facts. This shortcut changes matching beyond D-178’s permitted restoration seams.

6. **Medium — memo insertion can discard a completed hard-deny hit.**  
   File: [deny.rs:812](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:812).

   **Failing budget case:** match `/h/u/.npmr?` against the `.npmrc` probe with enough budget for `glob_hit_uncached` to finish successfully, but insufficient allocation budget for the following memo insertion. The cache charge exhausts the budget after `h = Some("credential-read")` has been established. `Hits::extend` then rejects that hit because the budget is exhausted.

   **Fix:** reserve memo storage before matching, skip caching without exhausting the evaluation budget, or preserve the established hit before attempting optional cache work. §8 requires earlier hits to survive exhaustion.

7. **Low — memo lookups allocate before charging.**  
   File: [deny.rs:808](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:808).

   **Failing budget case:** warm a memo entry, then call `glob_hit_folded` with sufficient compute and zero allocation budget. Constructing `(pl.to_owned(), role)` allocates the lookup key, and the cached result returns without any allocation charge or exhaustion.

   **Fix:** use a borrowed lookup key or charge its allocation before construction. This is a new §8 violation.

8. **Low — required clippy verification fails in the timing refactor.**  
   Files: [deny.rs:683](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:683), [deny.rs:2181](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:2181).

   **Failing check:** the orchestrator’s workspace clippy run reports needless borrows at lines **683, 689, 695, 698, and 2181**.

   **Fix:** remove the redundant references. The old cache-key clippy finding is closed; these errors are new.

9. **Low — the fuzz split drops protected-folder wildcard coverage.**  
   Files: [adversarial_fuzz.rs:389](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/tests/adversarial_fuzz.rs:389), [adversarial_gate.rs:654](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/tests/adversarial_gate.rs:654).

   Moving disk-dependent assertions out of the virtual engine is justified. The replacement does not preserve their coverage, however: the generator excludes wildcard components for four protected trees, while the disk test covers only Atrium data and `.gnupg`, in five fixed lines.

   **Lost cases:** wildcard spellings such as `~/.config/gcl?ud/credentials.db` and `~/Library/Keych?ins/login.keychain-db`, including their generated wrapper/substitution forms, are no longer asserted. The replacement fixture does not contain either tree.

   **Fix:** migrate the excluded generated subset to disk-backed fixtures, including all four families and the affected command shapes.

## Test gaps

**Round-4 findings:** closure here refers to their cited defects.

| Finding | Status |
|---|---|
| R4-1 | Closed: protected-set cache removed. |
| R4-2 | Closed: incomplete builds cannot be reused. |
| R4-3 | Cited cases closed; identical-argv variant fails finding 1 above. |
| R4-4 | Closed: attached non-path flag values are excluded. |
| R4-5 | Cited mixed-quoting case closed; findings 2–3 expose remaining provenance gaps. |
| R4-6 | Closed: tree-prefix inference replaced by filesystem matches. |
| R4-7 | Closed: dev’s linked-folder expectations restored; regression suite passes. |
| R4-8 | Closed: cache instrumentation removed; new accounting defect is finding 7. |
| R4-9 | Closed: cache-key type removed; new clippy failures are finding 8. |
| CR-P5-3 / R3-10 | Closed by D-182 and constructor/caller changes. |

**Earlier findings, individually:**

| Review 1 | Status | Review 2 | Status |
|---|---|---|---|
| R1-1 | Closed | R2-1 | Closed |
| R1-2 | Closed | R2-2 | Closed |
| R1-3 | Closed/withdrawn | R2-3 | Closed |
| R1-4 | Closed | R2-4 | Closed |
| R1-5 | Closed | R2-5 | Closed |
| R1-6 | Closed by D-176 | R2-6 | Closed |
| R1-7 | Closed | R2-7 | Closed |
| R1-8 | Closed | R2-8 | Closed |
| R1-9 | Cited defects closed | R2-9 | Closed |
| R1-10 | Original errors closed | R2-10 | Closed |
| R1-11 | Closed | R2-11 | Closed |
| R1-12 | Closed | R2-12 | Original implementation removed |
| O1 | **Open** | R2-13 | Original errors removed |
| — | — | R2-14 | Closed |
| — | — | R2-15 | Closed |
| — | — | R2-16 | Closed |
| — | — | R2-17 | **Open with O1** |

The **12 cited R2-2/R2-3 cases** still reach dev’s corresponding readings:

| Test | Restored handling |
|---|---|
| `k3_ordinary_lines_keep_devs_verdict` | `-c` exemption from stdin-code detection. |
| `round_5_major_the_last_command_of_a_chain_and_named_pipe_programs` | `&&` cwd handling and substituted basename. |
| `round_6_major_generated_compounds_inside_a_cd_chain` | Compound-aware cwd frames. |
| `round_6_ordinary_lines_keep_devs_verdict` | Substituted basename. |
| `round_8_ordinary_lines_keep_devs_verdict` | `sh -c` distinguished from stdin code. |
| `finding_7_text_piped_to_a_shell_is_code_however_it_is_spelled` | Substitution, heredoc and payload readings. |
| `round_6_item_4_generated_compounds_inside_a_piped_compound` | Compound parsing and piped-text placement. |
| `round_7_item_5_generated_substituted_wrappers` | Substituted wrapper readings. |
| `round_7_item_6_generated_wrapper_option_forms` | Original ambiguous-option readings. |
| `leftover_wrappers_shells_and_stdin_readers` | Original stdin/payload handling. |
| `round2_finding2_dev_decoded_payloads_hard_deny_under_full_access` | Restored decoders and payload readings. |
| `substituted_words_script_forms_and_xargs` | Deleted port test’s cited readings restored, with replacement coverage. |

The restoration retains dev’s bounds. The claim about `5c4d154f` is correct: K7 positional resolution, K9 parity, ANSI-C decoding, and globbed-`cd` resolution were absent. The function map and later corrections retain MCP/path-like handling, derived `-c` units, store probes, and the rev-4 hooks; the new defects above concern their implementation.

The P1/P2/P3 changes are justified, including same-shell `builtin eval` cwd invalidation. The ASCII-folding shortcut is removed. The Deny fallback’s suppression behavior is consistent with P3’s rule that Exhausted parts cannot be covered.

D-177’s budget constructor leaves default limits unchanged. D-182 is applied across production and test callers; remaining `PolicyEngine`/`DefaultPolicy` uses are recorded. No protocol-binding or app reference to `HOME_READONLY_COMMANDS` remains.

Add regressions for findings 1–7 and restore finding 9’s coverage. The remaining timing failure, final comparative timings, macOS verification, and demo must be resolved before the D-120 gate.