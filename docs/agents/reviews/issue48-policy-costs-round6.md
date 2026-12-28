# issue48-policy-costs review, round 6 (Neon)

## Verdict
**approve**

## Findings
None.

## Already on dev
None new in `f097099c..HEAD`.

## Checked and fine
- **Round 5 finding 1 (`i48_steps_are_noted_only_when_one_is_left_out` and handoff):** Fixed as requested in [tests.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/tests.rs#L1830-L1861) and [issue48-policy-costs.md](../../../docs/agents/handoffs/issue48-policy-costs.md#L138-L179). Switching `'-S` to `'--split-string=` keeps the exact 64 vs 65 step count while avoiding `TooLarge(Cap::Uses)`. The restored `i48_verdicts(&line)` loop requires `PolicyVerdict::Allow { .. }` strictly for `FullAccess` at 64 steps and `PolicyVerdict::Ask` for every other `(preset, left_out)` case (so `Deny` cannot silently satisfy it), alongside the lexer note and `!m.is_exhausted()` checks. It fails both under round 3's `>= MAX_STEPS` (64 steps) and without the `MAX_STEPS` note (65 steps).
- **Round 5 finding 2 (word-count threshold in handoff):** Fixed in [issue48-policy-costs.md](../../../docs/agents/handoffs/issue48-policy-costs.md#L106) ("25 words or more, `env -Z` included") and noted at [issue48-policy-costs.md](../../../docs/agents/handoffs/issue48-policy-costs.md#L175), matching `MAX_UNKNOWN_STARTS = 24` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2811), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4734)) and lines 86/131.
- **New test `i48_a_repeated_step_is_not_left_out`:** Verified in [tests.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/tests.rs#L1863-L1887) against `Steps::takes` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2996-L3007)) and `holds_words` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4611-L4631)). It fills `Steps` to `MAX_STEPS` (64) distinct `env` steps, then checks that repeated `env` steps (both index `0` and `MAX_STEPS - 1`) and a new non-`env` step (`nohup`) return `takes == false` with `left_out == false`, that a new `env` step returns `takes == false` with `left_out == true`, and that `!m.is_exhausted()`. It fails if a repeated `env` step sets `left_out`, if a non-`env` step sets `left_out`, or if a new `env` step fails to set `left_out`. Both tests are deterministic, purely in-memory, OS-independent, and leave no files or processes behind.
- **Visibility change in `shell.rs`:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2814) and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2989-L2998) only widen `MAX_STEPS`, `Steps`, `Steps.kept`, `Steps.left_out`, and `Steps::takes` from private to `pub(super)` inside private `mod shell;` ([mod.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L27)); no behaviour change and no name clash with `dev/mod.rs`.
- **Handoff consistency & owned paths:** All updated figures and claims in [issue48-policy-costs.md](../../../docs/agents/handoffs/issue48-policy-costs.md) match the code (including `6,517,398` vs `6.5`M units, 64/65/66 step mechanics where 66 hits `12 + 13 = 25 > MAX_UNKNOWN_STARTS`, and the honest "Not verified" note for the round 5 tests). `git status` is clean, and `f097099c..HEAD` touches only owned paths (`shell.rs`, `tests.rs`, and the handoff).
