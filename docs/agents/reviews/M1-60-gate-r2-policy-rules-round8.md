<!-- Reviewer: Gemini 4 Neon (xhigh) via agy, read-only. Round 8 = agent/opus/M1-60-gate-r2-policy-rules 3984907..e491dfb. 2026-12-09. -->

# M1-60 review, round 8 (Neon)

## Verdict
**approve**

Round 8 (`e491dfb`) cleanly resolves round 7's sole finding by unifying `~`-head classification behind a single `tilde_head` predicate shared by `mcp_unopenable` and `mcp_candidate`. Both `>= 4096`-byte `~` prose regressions (non-ASCII `> 255`-byte heads asking and 31 entries exhausting `AllocationBudget` ahead of a Tier 1 `atrium-self` HardDeny) now return their expected verdicts, round 6's `~user` shrinking cases remain held via `Unread(UnsupportedTildeForm)`, no HardDeny from `883f5da` is lost, all five gate findings (4, 5, 7, 8, and 11) and earlier rounds' fixes remain intact, and the full `atrium-core` test suite passes cleanly.

## Findings
None.

## Round 7 findings
- **Finding 1 (Minor — `mcp_unopenable`'s `tilde_user` check omitting whitespace exclusion and sending `>= 4096`-byte `~` prose into Tier 1 resolution):** **Fixed.** `tilde_head` (`TildeHead::{NoneOrHome, User, Prose}`) in [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/evaluate.rs#L2897-L2925) now drives both `mcp_unopenable` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/evaluate.rs#L2991-L2992), exempting only `TildeHead::User` from `normalized_len >= MCP_PATH_MAX`) and `mcp_candidate` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/evaluate.rs#L3005-L3007), routing `TildeHead::Prose` to `McpCandidate::Literal`). All three concrete cases (`~5 min: <90×中>/` + `a/`×2048 → `Allow`, 31 × `~ {i}/` + `a/`×2050 → `Allow`, and those 31 strings ahead of `Application Support/Atrium/atrium.db` → `HardDeny("atrium-self")`) are covered and pass in `r8_tilde_prose_is_measured_by_total_length` ([m1_gate_r2_rules.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/tests/m1_gate_r2_rules.rs#L1648-L1681)), while round 6's `~user` cases (`~systemd-coredump<proj>/<252a>/×16 r<home>/.ssh/id_rsa` and `~root/` + `a/`×2048) stay held in `r7_tilde_user_values_are_not_measured_by_total_length` ([m1_gate_r2_rules.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/tests/m1_gate_r2_rules.rs#L1588-L1635)).

## Gate findings
- **Finding 4 (MCP paths checked as writes + whitespace paths):** **Fixed (within M1-60's scope)** — `AccessMode::ReadWrite`, whitespace-containing paths, bare names, 3-tier isolation, normalized D-232 checks, and unified `tilde_head` handling all pass (`f4_*`, `r2_f2`, `r2_f3`, `r3_f1`, `r3_f2`, `r4_f1`, `r4_f2`, `r5_f1`, `r5_f2`, `r5_f3`, `r6_f1`, `r6_f2`, `r7_*`, `r8_*`); `dev`'s `Role::Write` remains M1-59's scope.
- **Finding 5 (directory change hiding a lower-ranked `Deny`):** **Fixed** — `AllowRules::None` in [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/evaluate.rs#L929-L950,L3580-L3645) and [rules.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/rules.rs#L675-L702,L922-L926) is untouched since round 1; `f5_a_directory_change_does_not_hide_a_lower_deny` and `f5_controls` pass.
- **Finding 7 (Allow prefix rules on §4 wrappers):** **Fixed** — [rules.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/rules.rs#L117-L285,L1044-L1057), [rule-form.ts](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/app/src/chat/rule-form.ts#L575-L705), and [rule_validation_fixtures.json](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/rules/rule_validation_fixtures.json#L165-L243) stay 1-to-1 and pass (`f7_*`).
- **Finding 8 (`file:` URLs in `evaluate_fetch`):** **Fixed** — [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/evaluate.rs#L2603-L2837) (`file_url_paths`, `file_url_readings`, `percent_decode`, up-front §8 charging) is untouched since round 2; `f8_*`, `r2_f1`, and `r2_f4` pass.
- **Finding 11 (Security UI text and rev 4 §9):** **Fixed** — [Security.tsx](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/app/src/ui/Security.tsx#L42), [security.test.ts](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/app/src/ui/security.test.ts#L131-L135), and [m1-policy-rev4.md](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/docs/contracts/m1-policy-rev4.md#L263) accurately reflect D-223/D-225.

## Checked and fine
- **Shared `tilde_head` predicate & edge cases ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/evaluate.rs#L2897-L3013)):**
  - Non-`~`, bare `~`, `~/…`, and `~//…` return `NoneOrHome` (no change to home-relative paths or `>= 4096`-byte `~/…` skips).
  - `~user`, `~user/…`, `~user//…`, `~user/a b/…` (whitespace only after the first `/`), `~+/…`, `~-/…`, `~0/…`, `~./…`, and `~../…` return `User`: exempt from `normalized_len >= MCP_PATH_MAX`, classified as `McpCandidate::Path`, and resolved in O(1) to `Unread(UnsupportedTildeForm)` with zero `lstat`s.
  - `~` prose with whitespace before the first `/` (`~5 minutes`, `~ a/…`, `~ /…`, `~\t/…`) returns `Prose`: measured by `normalized_len >= MCP_PATH_MAX`, while `< 4096`-byte prose or any string containing `..`, `%`, or `\` still enters `McpCandidate::Literal` as `./…` (keeping `~ a/../../.ssh/id_rsa` and `~ dir/unit link` HardDenied).
  - `after.find('/')` slices only at an ASCII `'/'` boundary or `after.len()` (panic-free for all UTF-8).
- **§8 accounting ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/evaluate.rs#L2887-L2892)):** `MCP_CANDIDATE_PASSES = 13` strictly upper-bounds `mcp_candidate`'s worst-case linear passes (at most 10 when starting with `~` and 9 otherwise, zero heap allocation).
- **`883f5da` HardDeny preservation & path ownership:** Tier 0 (`dev::path_like` in `883f5da`'s exact order + `dev::check_path_strings`) executes before Tiers 1–2 and before `mcp_unopenable`; `resolve_kv_hard_deny_aliases` is untouched across `883f5da..HEAD`; [resolve.rs](file:///home/rodrigo/atrium-wt/M1-60-gate-r2-policy-rules/crates/atrium-core/src/policy/v4/paths/resolve.rs#L57,L353-L385)'s `PROCESS_PATH_DEPTH` fix is unchanged since round 5.
- **Test runs (toolchain 1.99.1, `CARGO_TARGET_DIR=/home/rodrigo/.t60n`):**
  - `cargo test -p atrium-core --test m1_gate_r2_rules`: 29/29 passed.
  - `cargo test -p atrium-core --test m1_gate_bypasses -- r4_f1_f2 r9_f4 r10_f3 r11_f5`: 4/4 passed.
  - `cargo test -p atrium-core`: full crate suite passed (exit 0, 0 failed).
  - Worktree verified clean (`git status -s` and `git diff --check 883f5da..HEAD` empty).
