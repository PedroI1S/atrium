# M2S1-04-pty review, round 11

**Reviewer:** Gemini 4 Neon via agy, read-only  
**Commit:** `e9fd5c84` (`017be485..e9fd5c84`, full range `ba4c285e..e9fd5c84`)

**Verdict: request changes**

Reviewed `git diff 017be485..e9fd5c84` and re-checked `git diff ba4c285e..e9fd5c84` as a whole. Only `crates/atrium-host/tests/m2s1_pty.rs`, `docs/agents/handoffs/M2S1-04-pty.md`, and `docs/agents/reviews/M2S1-04-pty-round10.md` changed across `ba4c285e..e9fd5c84`; no non-test code changed. `Home::new_in` itself fixes Round 10 Finding 1, but the new test `a_home_never_removes_a_folder_it_didnt_make` reintroduces the same pattern for its own scratch parent directory.

## Findings

1. **Low — `a_home_never_removes_a_folder_it_didnt_make` deletes and adopts a pre-existing `pty-guard-<pid>` path it did not create** (`crates/atrium-host/tests/m2s1_pty.rs:1355-1367`)
   - The new test computes a deterministic path `parent = CARGO_TARGET_TMPDIR/pty-guard-<pid>`, then runs:
     ```rust
     let _ = std::fs::remove_dir_all(&parent);
     std::fs::create_dir_all(&parent).expect("create the scratch folder");
     let _scratch = Scratch(parent.clone());
     ```
   - **Concrete failures:**
     - **Pre-existing folder or symlink at `pty-guard-<pid>`:** Under the same PID-reuse / cached-`target/tmp` conditions from Round 10 Finding 1, if `CARGO_TARGET_TMPDIR/pty-guard-<pid>` already exists as a directory or symlink before the test runs, line 1365 unconditionally deletes that directory (and its contents) or symlink—a path this test did not make.
     - **Ignored `remove_dir_all` error followed by `create_dir_all`:** Because line 1365 discards errors (`let _ = ...`), if removing a pre-existing directory or symlink to an existing directory fails, `create_dir_all(&parent)` still returns `Ok(())`, adopting the existing folder/target so the test writes into it and `Scratch::drop` attempts `remove_dir_all(&parent)` again on exit.
   - **Fix:** Create the test's scratch parent atomically without pre-deleting it—either reuse `let scratch = Home::new(); let parent = &scratch.dir;` (which shares `NEXT` safely across threads and cleans up on drop), or allocate `pty-guard-<pid>-<n>` in `CARGO_TARGET_TMPDIR` with `std::fs::create_dir` retrying on `AlreadyExists`.

## Check summary

- **1. Finding 1 (`Home::new_in` ownership, error handling, retry termination):**
  - `Home::new_in` (`crates/atrium-host/tests/m2s1_pty.rs:211-232`) now creates and canonicalizes `parent` (`CARGO_TARGET_TMPDIR`) first and creates the leaf `pty-<pid>-<n>` with `std::fs::create_dir`, which fails with `AlreadyExists` on any pre-existing directory, file, or symlink (valid or dangling). `Home::new` / `Home::new_in` can no longer own or remove a folder or symlink it did not create, and `Home::borrowed` never deletes (`owned == false`).
  - Every `create_dir` error other than `ErrorKind::AlreadyExists` panics (`panic!("create temp home {}: {err}", dir.display())`), as do `create_dir_all(parent)` and `canonicalize(parent)`.
  - Retry termination: on a real filesystem, each `AlreadyExists` increments `next` by 1 and the loop ends after `k + 1` attempts for `k` colliding `pty-<pid>-*` entries (note: there is no explicit iteration cap because `AtomicU32::fetch_add` wraps modulo `2^32`, though `2^32` colliding entries in one directory cannot arise in practice; adding a small attempt bound is optional hygiene).
  - **Open:** `a_home_never_removes_a_folder_it_didnt_make` itself can remove/adopt a pre-existing `pty-guard-<pid>` folder or symlink—see Finding 1.
- **2. New test effectiveness, isolation, and cleanup:**
  - **Proves the `Home::new_in` fix:** Yes. With the old `create_dir_all` + `canonicalize`, `Home::new_in(&parent, &next)` starting at `0` adopts `pty-<pid>-0` and fails `assert_eq!(made.file_name(), Some("pty-<pid>-2"))`; if `-0` were skipped but symlinks were followed, `-1` would resolve to `linked`, failing both the filename check and the post-drop preservation of `linked/keep`.
  - **Concurrency:** Uses a distinct `pty-guard-<pid>` directory and local `AtomicU32`, so it does not disturb or depend on other tests running concurrently in the same binary (though it collides with a pre-existing `pty-guard-<pid>` on disk—see Finding 1).
  - **Cleanup:** `_scratch` drops after `home` on both pass and panic, removing `parent` and its contents; `target/r14/tmp` had 0 entries before and after.
- **3. Other changes (drop order, assertions, non-test code):** Pass. Across `017be485..e9fd5c84` only `Home::new`/`Home::new_in`, the new test, and the handoff changed. Across `ba4c285e..e9fd5c84`, `Terminal` (`_home` last), `KillOnDrop` (`SIGKILL` before `Option<Home>` drop), `Home::drop`, `s10_non_reading_shell_doesnt_block_output`, all existing assertions, and all non-test files are unchanged.
- **4. Handoff Rounds 14 and 15 accuracy:** Accurate. Round 14 now includes the `157 passed, 0 failed, 8 ignored` breakdown; Round 15's summary of the `Home::new_in` fix, the new test's assertions, the `158 passed, 0 failed, 8 ignored` counts (lib 81, `adversarial_supervise` 9, `lifecycle` 5, `m2s1_daemon_peer` 0/8 ignored, `m2s1_daemon_peer_hostile_macos` 0, `m2s1_pty` 26, `m2s1_supervise` 3, `peer` 3, `supervise` 31, doc-tests 0), and 0 entries in `target/r14/tmp` all match the tree and my runs (modulo Finding 1 on the new test's `Scratch` setup).

## What I ran

Toolchain `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, offline/locked, worktree clean before and after (`git status --short` empty).

- `ls -la target/r14/tmp` (before): **0 entries** (only `.` and `..`).
- `cargo fmt --all -- --check`: **passed**.
- `cargo clippy --locked --offline --target-dir target/r14 -p atrium-host --all-targets -- -D warnings`: **passed** (0 warnings).
- `cargo test --locked --offline --target-dir target/r14 -p atrium-host`: **passed** (**158 passed, 0 failed, 8 ignored** — lib 81, `adversarial_supervise` 9, `lifecycle` 5, `m2s1_daemon_peer` 0 passed / 8 ignored, `m2s1_daemon_peer_hostile_macos` 0, `m2s1_pty` 26, `m2s1_supervise` 3, `peer` 3, `supervise` 31, doc-tests 0).
- `ls -la target/r14/tmp` (after full suite): **0 entries**.
- `cargo test --locked --offline --target-dir target/r14 -p atrium-host -q` followed by `cargo test --locked --offline --target-dir target/r14 -p atrium-host --test m2s1_pty -- --test-threads=1`: **passed** (all targets matched the 158/0/8 counts; `m2s1_pty` single-threaded 26 passed, 0 failed).
- `ls -la target/r14/tmp` (after single-threaded run): **0 entries**.
- Policy note: `read_file` on a truncated command-output log under `its own log folder` was denied by the pre-tool hook (`path outside the worktree`); did not work around it (read the repo files directly instead).

## What I only read

- `docs/agents/reviews/M2S1-04-pty-round10.md`, `docs/agents/handoffs/M2S1-04-pty.md` (including Rounds 14 and 15), `git diff 017be485..e9fd5c84`, `git diff ba4c285e..e9fd5c84`, and `crates/atrium-host/tests/m2s1_pty.rs` (`KillOnDrop`, `Home`, `Spec`, `Terminal`, daemon helper/cleanup, direct `Pty::spawn` sites, and `a_home_never_removes_a_folder_it_didnt_make`).
- Mutating `Home::new_in` back to `create_dir_all` to observe test failure, pre-populating `pty-guard-<pid>`, and native macOS execution were verified by code inspection only (not executed, read-only review).
