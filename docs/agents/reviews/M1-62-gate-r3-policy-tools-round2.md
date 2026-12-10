<!-- Reviewer: GPT-6.1 Sol via Codex (D-235), read-only. Round 2 = agent/opus/M1-62-gate-r3-policy-tools 697cf25..5a8baec. 2026-12-09. -->

# M1-62 review, round 2 (Codex Sol)

## Verdict

**request changes**

Commit `5a8baec` fixes the five original cases, and the regression suites pass. One Major remains in the re-audited format options: valid Git placeholder modifiers bypass the new signature-verification guard and permit explicitly selected configured command execution.

## Findings

### 1. Major — Modified signature placeholders bypass the configured-command guard

- **Where:** [trees.rs:480](/home/rodrigo/atrium-wt/M1-62-gate-r3-policy-tools/crates/atrium-core/src/policy/v4/tools/trees.rs:480), `git_format_runs_command`.
- **Cause:** The guard searches only for contiguous `%G`. Git accepts `+`, `-`, or a space between `%` and the placeholder, removes that modifier, then processes `G` through `check_commit_signature`. Thus `%+GS`, `%-GS`, and `% GS` still invoke the configured verifier for signed commits. See [Git’s formatter implementation](https://raw.githubusercontent.com/git/git/master/pretty.c).
- **Concrete cases, settings, and verdicts:** In a repository containing a signed commit and a configured `gpg.program`, `git log --format=%+GS`, `git show --pretty=format:%-GS`, and `git log '--format=% GS'` bypass this guard. Code-traced verdict: **Allow** in default Home, Home + Allow Any, Home + matching CommandPrefix, and FullAccess. Expected: non-rememberable **Ask** for the explicitly selected configured command. These are code-traced cases, not newly executed reproductions.
- **Fix:** Recognize modified signature placeholders, or conservatively reject such formats. Add regression cases for all three modifiers across all four settings.

## Round 1 findings

- **1:** Fixed — initial `git grep --` pattern handling and implicit-root checks pass.
- **2:** Fixed — symbolic and hard-link directory-derived destinations, including implicit cwd destinations, pass.
- **3:** Fixed — `curl --url` is unlisted; local-file URLs and scheme-position globs ask.
- **4:** Fixed — per-directory exclusion files and worktree-relative `-X` reads are unlisted.
- **5:** Original cases fixed — `--alternate-refs` and archive `--format` are unlisted; the expanded format audit has the remaining finding above.

## Gate findings

- **1:** Fixed — patch/data-driven writers ask; explicit operands retain HardDeny checks.
- **2:** Fixed — copy-derived destinations and link-target/destination checks pass.
- **3:** Fixed — recursive `git grep` checks include the initial-`--` case.
- **5:** Original driver options fixed; explicit configured execution remains possible through modified signature placeholders.
- **6:** Fixed — separate-word device outputs and linked protected outputs pass.
- **7:** Fixed — force-push protection survives bare `--recurse-submodules`.

## Checked and fine

- `m1_gate_r3_tools`: **23 passed**.
- `m1_gate_r2_tools`: **42 passed**.
- `m1_gate_bypasses`: **124 passed**, including all four required budget tests.
- `d208_a_deep_cd_chain_fits_the_budget`: passed.
- No §8 budget limits changed; no HardDeny regression against `0839737` identified in the inspected changes and regression coverage.
- No additional protected-path, device, derived-name, curl URL, or outside-workspace deletion bypass identified.
- No repository files changed; no commits made.