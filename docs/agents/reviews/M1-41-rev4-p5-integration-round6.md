# M1-41-rev4-p5-integration (P5): review round 6

Reviewer: Codex GPT-6.1 Sol `high`, read-only (rodrigo's machine). Writer: Opus 5.5 (D-183: ran core tests, clippy and timings). **D-155 count: 12 → 17 → 10 → 9 → 9 → 8** (7 new + R5-9 partly open).

## Verdict

**Request changes — 7 new findings; R5-9 remains partly open.** That is **8 confirmed open findings**, below round 5’s count of 9.

Reviewed `git diff dev...HEAD` at `65c0809`, using the current requirements on `dev`. No files were modified. Repository runtime cases below are confirmed by source tracing, not local test execution.

The orchestrator’s Linux verification currently reports **1,137 passed, 0 failed, 0 ignored**, with fmt and workspace clippy clean. Repeated runs and comparative timings are still pending.

## Findings

1. **Medium — occurrence matching swaps nested and outer units’ provenance.**  
   File: [dev/deny.rs:2123](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:2123).

   **Failing case:** home contains protected `.npmrc`, ordinary literal `.npmr?`, and ordinary `proj/.npmra`:

   ```sh
   sh -c 'cat ".npmr?"'; cd proj && cat .npmr?
   ```

   P1 stores the outer `cat` before the nested `cat`: it parses outer units first, then appends nested scripts. Dev’s lexer places the nested `cat` immediately after its shell parent. Both counts equal two, so ordinal matching assigns the outer unit’s unquoted provenance to the nested unit in home. Its `.npmrc` probe falsely HardDenies. FullAccess should Allow.

   **Fix:** associate occurrences by source position and nesting context. Equal argv counts do not establish corresponding order.

2. **High — double-quoted variables still suppress the required filesystem expansion.**  
   File: [evaluate.rs:869](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:869).

   **Failing case:** create `~/.config/gcloud/credentials.db`, then check:

   ```sh
   cat "$HOME"/.config/gcl?ud/credentials.db
   ```

   `word_plain` rejects `$` only when its byte is unquoted. Double-quoted `$HOME` therefore qualifies, although the shell expands it and P2 reads it literally. P2’s literal fallback sets `expanded = true`; its empty match list then suppresses expansion through `Hooks::expand`.

   Dev’s lexical reading expands `$HOME`, but its probes contain the tree and `tree/x`, not this filename. The call consequently loses dev’s disk-backed HardDeny and Allows under FullAccess.

   **Fix:** retain the distinction between double quotes, single quotes and escapes when deciding whether P2 read a word as written. Dynamic bytes inside double quotes must also prevent reuse of P2’s literal answer.

3. **Medium — moving quoted class members can manufacture a range.**  
   File: [dev/deny.rs:250](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:250).

   **Failing case:** with protected `.npmrc`:

   ```sh
   cat .npmr[a-'-'z]
   ```

   `mixed_pattern` removes the quoted hyphen from the middle and appends it, changing cooked `[a--z]` into `[a-z-]`. The new range matches the `.npmrc` probe and falsely HardDenies.

   The original shell pattern does not match `.npmrc`; dev’s original glob compilation also rejects the reversed `a--` range. A read-only Bash pattern check confirmed the original misses and the rewritten pattern matches.

   **Fix:** preserve range boundaries and endpoints when translating provenance. Reordering individual members is insufficient.

4. **Medium — the new mixed-pattern parser performs quadratic work outside the budget.**  
   File: [dev/deny.rs:242](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:242).

   **Failing budget case:** call `glob_reading` on 8,192 unquoted `[` bytes followed by a quoted `-` and an unquoted `*`.

   Every unmatched `[` rescans the remaining suffix and rebuilds `members`. This executes over **33 million** inner iterations, plus repeated scratch allocations, after only linear precharges. The helper has no budget argument with which to stop this work.

   **Fix:** determine bracket closures once, use a linear traversal, and charge scratch storage before allocation. This violates §8’s scan, allocation and complexity requirements.

5. **Medium — the analysis cache has an unbounded cwd bucket and uncharged lookup scans.**  
   Files: [dev/deny.rs:698](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:698), [dev/deny.rs:722](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:722).

   **Failing case:** repeatedly check the same line, such as `cat README.md`, with distinct existing cwd overrides under the same home and protected paths.

   Each cwd appends another complete analysis to the line’s vector. `ANALYSES` limits distinct **texts**, so this bucket never reaches the limit. Later lookups linearly compare every stored cwd while charging for only one key. Retained memory and lookup work can grow without a corresponding bound or charge across calls.

   **Fix:** bound total `(text, cwd)` entries and retained storage, use a complete indexed key, and charge lookup work before performing it.

6. **Low — ASCII name comparisons are charged by entry count instead of bytes.**  
   File: [sensitive.rs:2846](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/paths/sensitive.rs:2846).

   **Failing budget case:** a cached listing contains 1,000 ASCII names of length 255, sharing a long prefix with the configured component.

   The two `folds_to` passes can lowercase and compare approximately 510,000 bytes, but receive only `2 * entries.len() + 1` compute units. The earlier ASCII-detection charge paid for a different scan.

   **Fix:** precharge the bytes examined by both comparisons, or charge each comparison through the budget. Comparing without copying preserves discovery semantics, but still requires compute charges under §8.

7. **Low — merged hook copies omit canonical-path and match allocations.**  
   Files: [evaluate.rs:945](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:945), [dev/deny.rs:163](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:163).

   **Failing budget case:** `cat proj/*` produces many filesystem matches. At the final hook-building loop, leave enough allocation budget for the quoted-byte vectors and `WordHook` structs, but insufficient budget to duplicate the matched paths.

   The charge succeeds, then `words.clone()` deep-copies `canonical`, `matches`, their vector storage and every `PathBuf` buffer. Those bytes are absent from the charge. Later occurrences also perform these copies through `w.clone()`.

   **Fix:** charge the complete deep-copy cost before copying, or construct the merged fallback without these eager copies.

## Test gaps

**Round-5 closure:**

| Finding | Status |
|---|---|
| R5-1 | Cited case closed; nested-order variant is new finding 1. |
| R5-2 | Cited escaped-hyphen case closed; new defects are findings 3–4. |
| R5-3 | Closed: extracted values retain suffix provenance. |
| R5-4 | Closed: cwd-dependent expansions are excluded from the fixed-cwd pass. |
| R5-5 | Closed: grep’s option-aware recursion reading is restored. |
| R5-6 | Closed: cache insertion no longer charges after establishing the hit. |
| R5-7 | Closed: glob-answer lookup uses a borrowed key. |
| R5-8 | Closed: orchestrator workspace clippy passes. |
| R5-9 | **Partly open:** all four trees and wrapper/substitution forms are restored, but the disk generator omits previously generated readers. |

The remaining **R5-9 coverage defect** is at [adversarial_fuzz.rs:592](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/tests/adversarial_fuzz.rs:592): the old generator includes `stat`, `file` and `less`; the replacement disk generator excludes all three. Cases such as `less ~/.config/gcl?ud/credentials.db` and their generated wrappers have therefore lost their assertions. Reuse the original reader set when migrating this subset.

**Earlier findings, individually:**

| Review 1 | Status | Review 2 | Status |
|---|---|---|---|
| R1-1 | Closed under D-145’s corrected gap scope | R2-1 | Closed |
| R1-2 | Closed | R2-2 | Closed |
| R1-3 | Closed/withdrawn | R2-3 | Closed |
| R1-4 | Closed | R2-4 | Closed |
| R1-5 | Closed | R2-5 | Closed |
| R1-6 | Closed by D-176 | R2-6 | Closed |
| R1-7 | Closed | R2-7 | Closed |
| R1-8 | Closed | R2-8 | Closed |
| R1-9 | Closed | R2-9 | Closed |
| R1-10 | Original errors closed | R2-10 | Closed |
| R1-11 | Closed | R2-11 | Closed |
| R1-12 | Closed | R2-12 | Original implementation removed |
| O1 | Final timing verification pending | R2-13 | Original errors removed |
| — | — | R2-14 | Closed |
| — | — | R2-15 | Closed |
| — | — | R2-16 | Closed |
| — | — | R2-17 | Pending with O1 |

The **12 cited R2-2/R2-3 tests** retain dev’s corresponding readings:

| Test | Source-confirmed handling |
|---|---|
| `k3_ordinary_lines_keep_devs_verdict` | `-c` exemption from stdin-code detection |
| `round_5_major_the_last_command_of_a_chain_and_named_pipe_programs` | `&&` cwd tracking and substituted basename |
| `round_6_major_generated_compounds_inside_a_cd_chain` | Compound-aware cwd frames |
| `round_6_ordinary_lines_keep_devs_verdict` | Substituted basename |
| `round_8_ordinary_lines_keep_devs_verdict` | Script distinguished from stdin code |
| `finding_7_text_piped_to_a_shell_is_code_however_it_is_spelled` | Restored substitution, heredoc and payload readings |
| `round_6_item_4_generated_compounds_inside_a_piped_compound` | Compound and piped-text placement |
| `round_7_item_5_generated_substituted_wrappers` | Substituted wrapper readings |
| `round_7_item_6_generated_wrapper_option_forms` | Original ambiguous-option readings |
| `leftover_wrappers_shells_and_stdin_readers` | Original stdin/payload handling |
| `round2_finding2_dev_decoded_payloads_hard_deny_under_full_access` | Restored decoders |
| `substituted_words_script_forms_and_xargs` | Cited readings retained with replacement coverage |

The restoration’s K7/K9/ANSI-C/globbed-`cd` claim remains correct for `5c4d154f`. The corrected function map retains derived `-c` units, MCP/path-like handling, store probes and rev-4 hooks. Existing P1/P2/P3 wiring changes remain justified, including `builtin eval` invalidating cwd. The ASCII-folding inference is removed.

I found no filesystem observations stored in the new cross-call caches. Their result keys account for the relevant text, paths, roles and protected-name inputs. That does not establish the accounting claim: findings 4–7 show work or allocation occurring outside the recorded charges. Add cold/warm budget-boundary tests, including exhaustion during recomputation and preservation of earlier hits.

D-177’s hidden budget constructor leaves production defaults unchanged. `HOME_READONLY_COMMANDS` is confined to the test fixture; app and generated bindings have no references.

Final comparative timings, remaining Linux verification stages, macOS verification and the demo remain required for the D-120 gate.