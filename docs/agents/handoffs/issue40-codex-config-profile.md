# issue40-codex-config-profile

Implemented in `crates/atrium-agents/src/codex/settings.rs`: profile selection now
recognizes `--config profile=NAME`, `--config=profile=NAME`, `-cprofile=NAME`,
`-pNAME`, and `-p=NAME`, alongside the existing spellings. Existing explicit
profile precedence and last valid argument precedence are preserved.

Five new unit tests cover all ten spellings, all 100 ordered pairs of spellings,
quoted config values, empty values, unrelated keys, missing trailing arguments,
and explicit profile precedence. These tests call the parser directly and read
no configuration files or real `~/.codex`.

CLI checks: installed version is `codex-cli 0.177.4`. Read `codex --help` and
`codex exec --help`; both advertise `-p`/`--profile` and deprecated
`-c`/`--config`, with no other profile/config-pair option names. Argument-parser
probes with `--version` succeeded at both root and `exec` level for:
`-p NAME`, `-pNAME`, `-p=NAME`, `--profile NAME`, `--profile=NAME`,
`-c profile=NAME`, `-cprofile=NAME`, `-c=profile=NAME`,
`--config profile=NAME`, and `--config=profile=NAME` (20 successful probes).
These probes verify accepted argument syntax, not config-loading semantics.

Requested profile compatibility finding: both help pages describe `-p` as
layering `$CODEX_HOME/<name>.config.toml` over base config. Atrium's
`record_profile` still inspects/hashes `[profiles.<name>]` tables, so its general
profile source and hooks inspection do not match that documented file-based
behavior. `profile_sets_summary` does already read the separate profile file
for `model_reasoning_summary`. No broader profile-loading changes were made;
the orchestrator should track this mismatch separately.

Other config-pair readers: `args_set_summary` in `settings.rs` already handles
both long forms and attached short forms; no change needed. Searching all of
`crates/atrium-agents/src/codex/` found no sandbox/approval extra-argument pair
reader. `adapter.rs` constructs `-c` MCP overrides, forwards extra arguments,
and derives approval facts from permission/options values; it does not parse
these pairs. No additional long-form gap was found there.

Verification so far: `cargo +1.99.1 fmt --all` and `git diff --check` pass.
The required target directory `/home/rodrigo/.t-issue40-target-dir` is outside
the writable sandbox; the first test attempt failed with a read-only filesystem
error, and escalation returned `approval request failed`. User permission to
use `/tmp/atrium-issue40-target-dir` is pending. Regression failure proof,
clippy, and the full `atrium-agents` tests have not yet run.

**Run by the orchestrator on the host** (2026-12-18, toolchain 1.99.1, the worktree's own `target/`): `cargo fmt --all -- --check` clean; `cargo clippy --offline --locked -p atrium-agents --all-targets -- -D warnings` clean; `cargo test --offline --locked -p atrium-agents` **351 passed, 0 failed**. The regression proof is left to the reviewer.

The commands the worker asked for (foreground):

```fish
env CARGO_TARGET_DIR=/home/rodrigo/.t-issue40-target-dir CARGO_BUILD_JOBS=8 cargo +1.99.1 test --offline -p atrium-agents --lib cli_profile_
env CARGO_TARGET_DIR=/home/rodrigo/.t-issue40-target-dir CARGO_BUILD_JOBS=8 cargo +1.99.1 clippy --offline -p atrium-agents --all-targets -- -D warnings
env CARGO_TARGET_DIR=/home/rodrigo/.t-issue40-target-dir CARGO_BUILD_JOBS=8 cargo +1.99.1 test --offline -p atrium-agents
```

For regression proof, temporarily restore only `cli_profile_override` to its
original implementation, leave the tests present, run the filtered command,
then restore the fix and rerun. No commits, pushes, merges, or contract changes.
