<!-- Reviewer: Claude Sonnet 5.5, read-only. Rounds 2–3 = agent/sol/M1-58-rust-1-100 5434561..d777e53. 2026-12-08. -->

# M1-58 review, round 2 (Sonnet)

## Verdict
**Approve, with two optional nits.** All three round 1 findings are fixed, and the mtime staleness rule is sound for these fakes. The clean-then-`--test <suite>` checks pass on both toolchains. Nothing new blocks the change. (Orchestrator: under D-120 the two nits go back to the task as round 4.)

## Findings

### 1. Nit — Non-`release` custom profiles and `--target` builds
- **Where:** the nested-build branch of `fake_bin` in `crates/atrium-agents/tests/common/mod.rs`.
- **Cause:** the nested build adds `--release` only when the profile directory is named `release`.
  - With `cargo test --profile foo`, the directory is `foo`, but the nested build is a debug build and writes to `debug/examples`. `fake_bin` then panics with "missing … after successful Cargo build". The error is clear, not silent.
  - With `--target <triple>`, the test profile is `target/<triple>/debug`, so `profile.parent()` is `target/<triple>`. The fallback `CARGO_TARGET_DIR` then points a nested host build at a nested location.
  - Both only matter when `CARGO_TARGET_DIR` is unset and the examples are missing or stale. Neither is used in this repo.
- **Fix:** optional. Pass `--profile <dirname>` (mapping `debug` to `dev`), or document that these two cases are unsupported.

### 2. Nit — The unknown-example panic
- **Where:** the `match example` in `fake_bin`.
- **Cause:** the panic doesn't list which names are allowed. It is fine as is; adding a third fake means adding a new `OnceLock` slot.

## Checked and fine
- **Round 1, finding 1 (single-suite runs):** after `cargo clean -p atrium-agents` and `rm -rf debug/examples`, each suite run on its own passed on 1.99.1 and on stable: `claude_adapter` 40, `codex_adapter` 25, `gate_withdraw` 3, `codex_policy_e2e` 4, `fake_bin_lookup` 1.
- **Round 1, finding 2 (bounded lookup):** `profile_dir` takes at most 5 ancestors and stops at the first one with a `deps/` or `build/` directory; `find_example` looks only in that profile's `examples/`. The unit test checks both layouts, debug and release, a missing example with an unrelated `<root>/examples/` present, and the eight-ancestor-deep case, which returns `None`.
- **Round 1, finding 3 (test duplication):** the layout test is in its own `tests/fake_bin_lookup.rs` and runs once. It includes `lookup.rs` through `#[path]`, so it does not compile `common/mod.rs`.
- **mtime staleness rule:**
  - a warm re-run did not rebuild the examples;
  - touching `src/lib.rs` caused no rebuild, which is correct: the fakes import no `atrium_*` crate (grep of both `examples/*-fake.rs`), so lib changes cannot make them stale;
  - touching `examples/codex-fake.rs` triggered exactly one nested `cargo build --example` (about 0.3–0.5 s), and the suite passed;
  - a skipped rebuild could only be wrong if the fakes started depending on the crate's lib code; a comment near the mtime check would help.
- **Race with workspace runs:** the nested build runs only when an example is missing or older than its source, which removes the race the orchestrator saw when it always built. The orchestrator's full verification of d777e53 (1.99.1 green, 1.100.1 tests green) is consistent with this.
- **`is_clean`:** unchanged since round 1, still equivalent to the old logic.
- **Tests weakened:** none; no assertion removed or test skipped in `git diff 5434561..d777e53`. The lookup test is stricter than before.
