# M2S1-02-git — partial

Status: **partial; not ready for review or merge**. No commit, merge or push was performed. Frozen declarations and files outside the owned paths were not edited.

## Implemented

- `Git::new` retains its supplied program, environment, empty-hooks path and recorder.
- Private `src/validation.rs`: lowercase hexadecimal `FileId` decoding, preserving non-UTF-8 bytes; refuses empty/odd/malformed encodings, NUL, absolute paths, empty components, dot/dot-dot components and `.git` components (case-insensitively). Enforces `MAX_PATH_BYTES` on decoded bytes without truncation.
- `commit` now validates selection count, message byte limit and encoded paths before its remaining stub. `file_diff` validates encoded paths and the 100-line context limit before its remaining stub. Valid requests still reach `unimplemented!`.

## Dependency preventing full verification

`crates/atrium-host/src/supervise.rs` has `unimplemented!("M2S1-04")` bodies for `CancelToken::{cancel,is_cancelled,cancelled}`. An implementation using the required cancellation API cannot execute normally against those bodies, and cancellation tests cannot pass. This file is outside this worker's ownership. No workaround or cancellation bypass was introduced. This dependency does not account for all unfinished implementation: most git bodies have not been implemented in this partial delivery.

## Exactly what remains

All 40 original acceptance stubs in `tests/m2s1_git.rs` remain unchanged and ignored. None of the numbered requirements is complete. Implement every remaining public method body, including:

1. Supervised, recorded process execution: intent/spawn/confirm/terminate/clear, failed-confirm cleanup, unverified cleanup, bounded concurrent pipe drains, deadlines and cancellation (including leader exit with descendants).
2. Discovery/version validation, worktree porcelain parsing, ref resolution, branch creation and tip-bound deletion; automatic-safe hook suppression.
3. S7 ancestor/ownership/mode/no-follow validation, worktree registration and safe creation/removal. Filesystem checks for decoded FileIds, gitlink/directory rejection and tracked-deletion acceptance are still absent.
4. Status, both diff scopes, merge-base refusal, unborn HEAD, untracked paths, symlink text, conflicts without hunks, binary/rename handling, all line/file/serialized response limits and omission counts.
5. Temporary-index fingerprinting that leaves the real index unchanged; commit-info lookup.
6. S5 selected-path commit, literal pathspec environment, intent-to-add tracking/removal, HEAD precondition and verified failure/cancel cleanup.
7. S4 push spec: remote validation, single expanded URL, fixed-point rewrites, mirror refusal; exact bounded argv, Unknown after interrupted spawn, branch revalidation and upstream installation.
8. S6 merge preview/blockers/tip checks, exact merge command, abort and honest cleanup verification; PR creation and its input/output bounds.
9. Replace and un-ignore every acceptance stub only after adding its real assertions. Add isolated temporary-repository tests for missing coverage using fixed identity, null global config, no system config and no network. Run every required S3–S7, S9, S13, S14 and S18 test. No full promise is covered by this partial delivery.

## Tests and promise mapping

Six unit tests in `src/validation.rs` cover only input-validation portions of requirement 2 and S14:

- `literal_and_non_utf8_names_round_trip`
- `malformed_encodings_are_invalid`
- `escaping_and_git_metadata_paths_are_invalid`
- `path_limit_is_in_decoded_bytes_and_never_truncates`
- `commit_selection_and_message_limits_are_refused`
- `context_limit_is_refused_without_truncation`

The latter two tests were run red (missing helper functions), then implemented and run green. The original acceptance tests were not weakened or renamed. These unit tests never invoke git or touch home/configuration/credentials.

## Verification

Toolchain: Rust 1.99.1. Installed git: 2.56.1. All cargo builds used `/tmp/atrium-m2s1-02-target-dir` with four jobs and offline mode.

- `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-02-target-dir CARGO_BUILD_JOBS=4 cargo clippy --offline -p atrium-git --all-targets -- -D warnings`: passed.
- `env CARGO_TARGET_DIR=/tmp/atrium-m2s1-02-target-dir CARGO_BUILD_JOBS=4 cargo test --offline -p atrium-git`: **6 passed, 0 failed, 40 ignored**; 0 doctests. Exit success does **not** satisfy the task gate.
- Formatting applied with `cargo fmt --all`.

The git behavior suite has not run on either git 2.39 or 2.56.1 because it remains stubbed. After implementation, run the full suite against both versions; no alternate git was downloaded. No subprocesses were launched by the tests, and all launched cargo/fmt commands completed.
