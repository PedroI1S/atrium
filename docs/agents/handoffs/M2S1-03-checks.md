# M2S1-03-checks — partial

Status: **partial**, 2026-12-13. The runner is blocked on **CR-28** in `docs/agents/change-requests.md`. No commit, push or merge was made. Frozen declarations and fixtures are unchanged.

Implemented `parse`, `sha256_hex` and `run_config`. Parsing preserves check and environment file order, applies defaults, validates string/table checks and timeouts, handles stage-2 notices and unknown top-level tables (including arrays of tables), rejects refused environment keys and unsupported variable references, and bounds errors and notices. Worktree semantic strings and environment entries are refused over their byte/count limits. `run_config` copies the executable configuration into its snapshot without expansion or disk reads.

The parser tests were added/unignored before implementing the parser; the two fixture tests initially failed on the original stubs. The later worktree/notices limit test also failed before its implementation. A discarded runner draft attempted direct libc calls; compilation caught the workspace's `unsafe_code` denial. That draft and its dependency were removed. Cargo briefly added `libc` to the `atrium-checks` lock entry; that generated change was reversed, leaving `Cargo.lock` and `crates/atrium-checks/Cargo.toml` unchanged. No unsafe override was introduced.

## Blocker and remaining work

The contract's §2 permits unsafe code only in the host/platform boundary. The safe frozen supervision API does not expose SIGTERM or non-reaping natural-exit observation. `terminate` waits, then sends SIGKILL; calling `Child::wait`/`try_wait` beforehand violates its unreaped-leader precondition. Output EOF does not prove process exit. CR-28 requests safe host primitives or an equivalent combined supervision API; the runner work stopped on this contract point as instructed.

All `Runner` methods remain their original `unimplemented!("M2S1-03")` bodies. Requirements 3–10 remain: RunSink ordering and store-error pause/wake; FIFO, superseding and queue capacity; prepare execution and selection; shell, stdin and merged output pipe; filtered/expanded environment; timeout/cancel cleanup and shutdown; fingerprints; slots and runner separation. S2's execution and gate decisions, S8's markers/ownership/symlinks/resize, S13's recorder lifecycle and verified/unverified cleanup, and S15's bounded secure logs and disk failures are **not implemented or verified**. After CR-28 is resolved, implement these tests first, unignore all 19 runner stubs without renaming/weakening them, and add coverage where numbered requirements have no stub. Do not treat this partial suite's success as the task's Definition of Done.

## Tests and promise mapping

All tests are in `crates/atrium-checks/tests/m2s1_checks.rs`:

| Requirement / promise | Test | Coverage |
|---|---|---|
| §3.7 / requirement 1 | `fixtures_valid_parse_as_expected` | All 6 valid fixtures compared to complete expected JSON |
| §3.7 / requirement 1 | `fixtures_invalid_report_expected_errors` | All 15 invalid fixtures: 14 parse-error cases with expected line/substrings, plus byte-level non-UTF-8 rejection |
| Requirement 2 | `req2_env_references_and_refused_keys` | Refused key families, all four allowed references, unknown/malformed references |
| §3.7 defaults and types | `parser_defaults_and_strict_tables` | Defaults, reserved tables, required fields, timeout syntax/overflow, policies, worktree dir and unknown scalar keys |
| §3.7 / bounded config diagnostics | `parser_bounds_errors_and_environment` | Error count/bytes, env count/value limits |
| Semantic input/display caps | `parser_bounds_worktree_fields_and_notices` | Worktree path/ref byte caps; notice count/UTF-8-safe display cap |
| S2 snapshot construction, hash utility | `snapshot_and_sha256_are_exact` | SHA-256 known vector and exact config copy; execution promise still pending |
| S2, S8, S13, S15 runner promises | Original 19 runner stubs | Still ignored and unimplemented; no process/log promises claimed |

The byte loader's oversized/non-UTF-8 configuration handling belongs to the daemon; `parse` accepts `&str`. Store pruning, orphan sweeping and streams remain other tasks' responsibilities under the contract.

## Verification

Toolchain: repository-pinned Rust **1.99.1**. Commands ran offline, with four build jobs and `/tmp/atrium-m2s1-03-target-dir`; no build or clean used the main checkout's target folder.

- `cargo fmt -p atrium-checks` — passed.
- `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir CARGO_BUILD_JOBS=4 cargo clippy --offline -p atrium-checks --all-targets -- -D warnings` — passed.
- `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-03-target-dir CARGO_BUILD_JOBS=4 cargo test --offline -p atrium-checks` — **26 integration tests: 7 passed, 0 failed, 19 ignored**; **0 unit tests**, **0 doc tests**.
- `git diff --check` — passed before handoff creation.

No check child processes were spawned, and all cargo commands finished. A final process inspection showed only the command's sandbox wrapper and `ps`; no task process was left running. No tests read/write home, credentials or user configuration. A concurrent change to `crates/atrium-host/src/supervise.rs` appeared during this session; this worker did not edit it or include it in its owned changes.
