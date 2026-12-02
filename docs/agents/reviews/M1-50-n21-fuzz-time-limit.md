# M1-50-n21-fuzz-time-limit: review

Reviewer: Codex GPT-6.1 Sol `high`, read-only, at `ea49ea9`. Writer: the orchestrator (D-192).

## Verdict

**Approve — no open findings**, satisfying PLAN.md §8.4 / D-120.

The diff changes only `crates/atrium-core/tests/adversarial_fuzz.rs`: the bound rises from 40 to 120 seconds, with an explanatory comment, matching D-192 and N21 on `dev`.

## Findings

None.

- Every generated case still asserts `HardDeny` under Home, an allow-everything rule, and FullAccess. The seed, generators, iteration count, and verdict assertions are unchanged.
- The comment matches the recorded timing evidence. The guards in `crates/atrium-core/tests/policy.rs` are:
  - `pipe_to_shell_fan_out_is_linear_and_denied`: bounds evaluation and parsing at 1,000, 3,000, and 10,000 repetitions, plus a 120,000-brace input.
  - `engine_never_panics_on_garbage`: bounds oversized argument, brace, chained-`cd`, and wildcard workloads.
- No other files or timing bounds changed. `git diff --check` passes; the working tree is clean.

## Test gaps

Runtime tests were not run during this read-only review. The named guards detect targeted performance blowups through fixed time limits; they do not prove asymptotic linearity. No new coverage gaps were introduced.

## Verification (orchestrator, Linux, 2026-12-02)

At `ea49ea9`: fmt, clippy, workspace rc=0.
