# M1-41-rev4-p5-integration (P5): verification of round 3

Orchestrator, rodrigo's shift, **Linux**, 2026-11-30. Temporary branch `tmp/M1-41-verify-r3` = branch @ `1d0a509` + `dev` @ `9dcf194` (clean merge).

- **fmt:** OK.
- **clippy: 1 error.** `evaluate.rs:692`: "this `if` statement can be collapsed".
- **`scripts/check-protocol-ts`:** OK.
- **app:** typecheck OK, vitest 373/373, build OK.
- **workspace: 1098 passed, 24 failed, 0 ignored.** Round 2 on macOS was 1084/21/1.

The full panics and the clippy output are in the P5 worktree's `.orchestration/review-input/verify-r3-failures.txt` (rodrigo's machine). By suite:

| Suite | Failing tests |
|---|---|
| `--lib` | `policy::v4::evaluate::tests::home_readonly_reads_ssh_config_and_atrium_protected_paths_and_grep_pattern_relaxed` (got `HardDeny credential-read`; review 3 finding 2); `policy::v4::paths::p2_tests::round2_finding01_hit_preserved_after_later_exhaustion` |
| `adversarial_fuzz` | `random_spellings_of_sensitive_paths_are_always_hard_denied` |
| `adversarial_gate` | `finding_11_a_glob_inside_atriums_folder_names_is_blocked` |
| `adversarial_m1_18` | 17 tests. Most are at line 1325: Home `Glob ["~"]` with a store-file glob (`$HOME/.cargo/credentials.toml`, `.cargo/./credentials.toml`, …) **wanted Ask, got Allow**. Three are at line 166 (env split-string, wrappers). Also `p1_anchored_selectors_inside_their_roots_on_a_real_disk` (839) and `p1_search_globs_that_leave_their_roots` (867). |
| `adversarial_policy` | `leftover_wrappers_shells_and_stdin_readers` |
| `adversarial_regression` | `round_6_items_1_and_2_generated_globs_and_readers_reaching_a_linked_folder`, `round_7_item_1_generated_variables_and_ranges_in_glob_components` |

**Timings (Linux, prebuilt, one run each):**

| Suite | `dev` | P5 r3 |
|---|---|---|
| policy | 5.49 s | 11.67 s |
| adversarial_fuzz | 21.46 s | 47.39 s |
| adversarial_policy | 0.20 s | 0.52 s |
| adversarial_regression | 2.10 s | **18.10 s** |
| adversarial_ordinary | 0.26 s | 1.17 s |
| adversarial_gate | 0.15 s | 3.15 s |
| adversarial_m1_18 | 0.90 s | 7.13 s |
| adversarial_ledger | 0.31 s | 1.77 s |
| policy_rev4_section10 | n/a | 0.77 s |
| policy_rev4_properties | n/a | 21.59 s |

R2-17/O1 (the timings) is still open. The demo (`app/scripts/m1_demo.py`) wasn't run; it waits for a green workspace.
