# M2S1-04-pty review, round 12

**Reviewer:** Gemini 4 Neon via agy, read-only  
**Commit:** `7c7a9280` (`36a618b3..7c7a9280`, full range `ba4c285e..7c7a9280`)

**Verdict: approve**

Reviewed `git diff 36a618b3..7c7a9280` and re-checked `git diff ba4c285e..7c7a9280` as a whole. Across `ba4c285e..7c7a9280`, only `crates/atrium-host/tests/m2s1_pty.rs`, `docs/agents/handoffs/M2S1-04-pty.md`, `docs/agents/reviews/M2S1-04-pty-round10.md`, and `docs/agents/reviews/M2S1-04-pty-round11.md` changed; no non-test code changed. Round 11 Finding 1 is fixed cleanly with zero open findings.

## Findings

None.

## Check summary

- **1. Finding 1 (ownership/removal safety, error handling, retry termination):**
  - `a_home_never_removes_a_folder_it_didnt_make` (`crates/atrium-host/tests/m2s1_pty.rs:1353-1389`) dropped the `Scratch` wrapper and its `remove_dir_all`/`create_dir_all` on `pty-guard-<pid>`, replacing them with `let scratch = Home::new(); let parent = scratch.dir.clone();`.
  - Audited every `std::fs` / `fs::` call in `crates/atrium-host/tests/m2s1_pty.rs`: the only remaining `create_dir_all` is `create_dir_all(parent)` in `Home::new_in` (`line 212`), the only remaining `remove_dir_all` is `Home::drop` (`line 255`, gated on `self.owned`), and every owned `Home` is created exclusively via atomic `std::fs::create_dir(&dir)` inside a canonicalized `parent` (`lines 213-227`). `Home::borrowed` sets `owned: false` and never removes anything. No test in `m2s1_pty.rs` can own or remove a folder or symlink it did not create.
  - Every `create_dir` error other than `ErrorKind::AlreadyExists` still panics (`panic!("create temp home {}: {err}", dir.display())`), as do `create_dir_all(parent)` and `canonicalize(parent)`.
  - Retry termination: on any real filesystem with `k` pre-existing colliding `pty-<pid>-*` entries, `next.fetch_add(1, Ordering::Relaxed)` advances past them and succeeds on attempt `k + 1` (the theoretical `u32` wraparound case noted in round 11 cannot arise on a real directory).
- **2. New test effectiveness, isolation, and cleanup:**
  - **Proves the fix:** Yes. With the old `create_dir_all` + `canonicalize` in `Home::new_in`, `next` starting at `0` adopts pre-existing `pty-<pid>-0` and fails `assert_eq!(made.file_name(), Some("pty-<pid>-2"))`; if `-0` were skipped while symlinks were followed, `pty-<pid>-1` would resolve to `linked`, failing the filename check and removing `linked/keep` on drop.
  - **Concurrency:** `let scratch = Home::new();` allocates a unique `CARGO_TARGET_TMPDIR/pty-<pid>-<n>` using `Home::new`'s shared `static NEXT` counter, and `let next = AtomicU32::new(0);` is local to the test, so it neither disturbs nor depends on concurrently running tests.
  - **Cleanup:** `drop(home)` removes `parent/pty-<pid>-2`, and `scratch` drops at function exit (and during panic unwinding, after `home` by reverse declaration order), removing `scratch.dir` and its test fixtures without following the `link -> linked` symlink. `target/r14/tmp` had 0 entries before and after every run.
- **3. Other changes (drop order, assertions, non-test code):**
  - Pass. `git diff 36a618b3..7c7a9280` changes only the scratch parent allocation in `a_home_never_removes_a_folder_it_didnt_make` and adds Round 16 to `docs/agents/handoffs/M2S1-04-pty.md`.
  - Across `ba4c285e..7c7a9280`, all existing assertions, `Terminal` (`_home` last), `KillOnDrop` (`SIGKILL` before `Option<Home>` drop), `Home::drop`, `s10_non_reading_shell_doesnt_block_output`, direct `Pty::spawn` sites, and all non-test files are sound and unchanged from what was already verified.
- **4. Handoff Rounds 14 to 16 accuracy:**
  - Accurate. Round 14 (issue #55 fix, `Home`/`Spec`/`KillOnDrop` lifecycle, `157 passed, 0 failed, 8 ignored` breakdown), Round 15 (`Home::new_in` atomic `create_dir` fix, new test, `158 passed, 0 failed, 8 ignored` breakdown), and Round 16 (`let scratch = Home::new();` fix, removal of `Scratch`/`remove_dir_all`/`create_dir_all`, remaining `create_dir_all`/`remove_dir_all` sites, `158 passed, 0 failed, 8 ignored` and 0 entries in `target/r14/tmp`) match the diff and my runs. (Minor phrasing note, non-blocking: Round 16's "Nothing else touches folders" refers to `create_dir_all`/`remove_dir_all`; `a_home_never_removes_a_folder_it_didnt_make` still calls `create_dir`/`symlink` for its two fixtures inside `scratch.dir`.)

## What I ran

Toolchain `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, offline/locked, worktree clean before and after (`git status --short` empty).

- `ls -la target/r14/tmp` (before): **0 entries** (only `.` and `..`).
- `cargo fmt --all -- --check`: **passed**.
- `cargo clippy --locked --offline --target-dir target/r14 -p atrium-host --all-targets -- -D warnings`: **passed** (0 warnings).
- `cargo test --locked --offline --target-dir target/r14 -p atrium-host`: **passed** (**158 passed, 0 failed, 8 ignored**).
- `ls -la target/r14/tmp` (after full suite): **0 entries**.
- `cargo test --locked --offline --target-dir target/r14 -p atrium-host -q`: **passed** (**158 passed, 0 failed, 8 ignored** — lib 81, `adversarial_supervise` 9, `lifecycle` 5, `m2s1_daemon_peer` 0 passed / 8 ignored, `m2s1_daemon_peer_hostile_macos` 0, `m2s1_pty` 26, `m2s1_supervise` 3, `peer` 3, `supervise` 31, doc-tests 0).
- `ls -la target/r14/tmp` (after `-q` suite): **0 entries**.
- `cargo test --locked --offline --target-dir target/r14 -p atrium-host --test m2s1_pty -- --test-threads=1`: **passed** (**26 passed, 0 failed**).
- `ls -la target/r14/tmp` (after single-threaded `m2s1_pty`): **0 entries**.
- Policy note: one `grep -nE` alternation pattern command was denied by the pre-tool hook (`could not parse command`); I did not bypass it and used plain `grep -n "std::fs"` / `grep -n "fs::"` and `read_file` on the repo file instead.

## What I only read

- `docs/agents/reviews/M2S1-04-pty-round11.md`, `docs/agents/handoffs/M2S1-04-pty.md` (including Rounds 14–16), `git diff 36a618b3..HEAD`, `git diff ba4c285e..HEAD`, and `crates/atrium-host/tests/m2s1_pty.rs` (`KillOnDrop`, `Home`, `Spec`, `Terminal`, daemon helper/cleanup, direct `Pty::spawn` sites, all `fs::` call sites, and `a_home_never_removes_a_folder_it_didnt_make`).
- Mutating `Home::new_in` back to `create_dir_all` + `canonicalize` to observe the test failure and native macOS execution were verified by code inspection only (not executed, read-only review).
