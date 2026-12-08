<!-- Reviewer: Claude Sonnet 5.5, read-only (cross-provider for a GPT-6.1 Sol worker). Branch agent/sol/M1-58-rust-1-100 @ 5434561. 2026-12-08. -->

# M1-58 review, round 1 (Sonnet)

## Verdict
**Request changes.** The lookup logic is sound and `is_clean` is equivalent to the old code. Removing the on-demand `cargo build --example` calls made single-test-file runs fail, though. After `cargo clean -p atrium-agents`, `cargo test -p atrium-agents --test <name>` fails on both toolchains for `claude_adapter`, `codex_adapter`, `gate_withdraw` and `codex_policy_e2e`. A full `cargo test -p atrium-agents` passes on both. The three files other than `claude_adapter` built the example themselves before this change and no longer do.

## Findings

### 1. Major — Single-test-file runs no longer build the fake CLIs (regression)
- **Where:** `crates/atrium-agents/tests/common/mod.rs` (`fake_bin`), and the removed `OnceLock` plus `cargo build --example` blocks in `codex_adapter.rs`, `codex_policy_e2e.rs` and `gate_withdraw.rs`.
- **Cause:** Cargo builds examples only when `cargo test` runs with default targets. It does not build them for `--test <name>`. The worker deleted the self-build fallback, so a fresh or cleaned target dir has no `examples/*-fake`.
- **Evidence:** I used `CARGO_TARGET_DIR=/home/rodrigo/.t58r` and ran `cargo clean -p atrium-agents` before each run.

  | Run | Toolchains | Result |
  |---|---|---|
  | `--test claude_adapter` | 1.99.1 and stable | 3 passed, 38 failed |
  | `--test codex_adapter` | 1.99.1 and stable | 4 passed, 22 failed |
  | `--test gate_withdraw` | 1.99.1 and stable | 1 passed, 3 failed |
  | `--test codex_policy_e2e` | 1.99.1 and stable | 3 passed, 2 failed |
  | plain `cargo test -p atrium-agents` | 1.99.1 and stable | all green |

  - The failure message is "missing codex-fake near …; build the atrium-agents examples…".
  - `claude_adapter` already failed this way on `dev` ("build the examples first"). The other three did not, so the regression is real for them.
  - Once the full run has built the examples, later single-file runs pass.
- **Fix:** Restore the self-build in `fake_bin`, now shared in one place.
  - If `find_example` returns `None`, run `env!("CARGO") build -p atrium-agents --example <name>` and search again.
  - Keep `--offline` as before, and guard it with a `OnceLock` or a per-example lock.
  - The alternative, documenting that `--test` runs need `cargo build -p atrium-agents --examples` first, would be a regression against `dev` for three of the four suites.

### 2. Minor — The search can return a stale or unrelated binary
- **Where:** `find_example` in `tests/common/mod.rs`, which takes `.ancestors().skip(1).take(8)`.
- **Cause:** The first existing `examples/<name>` wins. Nothing checks that it is the current build, and it never checks the profile.
  - After the examples are built once, a later `--test X` run reuses them, even if `examples/*-fake.rs` has changed since.
  - Eight ancestors goes well past the target dir. Beyond `target/<profile>` it can reach `<target>/examples`, `<repo>/examples`, or `$HOME/examples/...` when `CARGO_TARGET_DIR` is a custom path like `/home/x/.t58r`.
  - Within one layout the nearest `<profile>/examples` is found first, so a cross-profile mix-up is unlikely.
- **Fix:** Bound the walk to the first ancestor named `deps` or `build`, or to the profile dir. Ancestor index 2 holds `<profile>` in the 1.99.1 layout and index 5 in the 1.100 layout, so the bound can be `take(6)`. A self-build per finding 1 would also cure staleness.

### 3. Nit — The lookup unit test runs four times
- **Where:** `#[test] finds_examples_across_cargo_layouts` in `tests/common/mod.rs`.
- **Cause:** `mod common;` is compiled into each of the four test binaries, so the test runs once per binary.
- **Fix:** Harmless, since each run uses a unique temp dir. It could move into a `#[cfg(test)]` unit test in the lib, or be kept as is.

## Checked and fine
- **`is_clean`:** the old logic returned false iff `decoded != text && !is_clean_raw(decoded)`, and true otherwise. The new `decoded == text || is_clean_raw(&decoded)` is exactly equivalent. The earlier `return false` is untouched.
- **Layouts:** confirmed the 1.99.1 layout (`debug/deps/<test>`) and the stable layout (`debug/build/atrium-agents/<hash>/out/<test>`). Both resolve to `debug/examples/` once the examples exist, and a custom `CARGO_TARGET_DIR` works.
- **Exe suffix:** `EXE_SUFFIX` handles `.exe` on Windows, and macOS has no suffix. `is_file()` is used.
- **Test coverage:** the diff removes no assertions and skips no tests. The only loss is the old `path.exists()` assert in `claude_adapter`, which `fake_bin` now covers with a panic. The unit test covers both layouts, a missing example, and the eight-ancestor bound.
- **Full run:** a plain `cargo test -p atrium-agents` after `cargo clean -p atrium-agents` builds the examples and passes on both toolchains. The earlier `--test claude_adapter` also passes once the examples are built.
