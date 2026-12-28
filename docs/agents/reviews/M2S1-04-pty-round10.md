# M2S1-04-pty review, round 10

**Reviewer:** Gemini 4 Neon via agy, read-only  
**Commit:** `5b35f266` (`ba4c285e..5b35f266`)

**Verdict: request changes**

Reviewed `git diff ba4c285e..5b35f266`. Only `crates/atrium-host/tests/m2s1_pty.rs` and `docs/agents/handoffs/M2S1-04-pty.md` changed; no non-test code changed. Checks 1, 2, and 4 pass; Check 3 has one open finding.

## Findings

1. **Low — `Home::new` uses `create_dir_all` + `canonicalize`, so `Home::drop` can remove a folder the test did not create** (`crates/atrium-host/tests/m2s1_pty.rs:204-216`, `crates/atrium-host/tests/m2s1_pty.rs:240`)
   - `Home::new()` constructs `CARGO_TARGET_TMPDIR/pty-<pid>-<n>` and calls `std::fs::create_dir_all(&dir)` followed by `std::fs::canonicalize(dir)`, then marks `owned: true` so `Home::drop` runs `std::fs::remove_dir_all(&self.dir)`.
   - `create_dir_all` returns `Ok(())` when `dir` already exists as a directory **or as a symlink to an existing directory** (`Path::is_dir()` follows symlinks).
   - **Concrete failures:**
     - **PID reuse against a pre-existing directory:** In a cached `target/tmp` (the exact setting of issue #55; this worktree's own `target/tmp` currently holds 840 pre-existing `pty-<pid>-<n>` directories) or a low-PID container/PID namespace where PIDs repeat across runs, `create_dir_all` silently adopts an existing `pty-<pid>-<n>` directory instead of creating a fresh one (exposing tests like `s10_close_hangs_up_before_killing` to stale files such as `shell.hup`/`job.hup`), and `Home::drop` deletes that pre-existing directory.
     - **Pre-existing symlink:** If `CARGO_TARGET_TMPDIR/pty-<pid>-<n>` is a symlink to another existing directory (even outside `CARGO_TARGET_TMPDIR`), `create_dir_all` succeeds, `canonicalize` resolves `self.dir` to the symlink's target, and `Home::drop` runs `remove_dir_all` on that target directory.
   - **Fix:** Ensure `CARGO_TARGET_TMPDIR` exists (`create_dir_all(tmp)`) and canonicalize `tmp` first, then create the leaf with `std::fs::create_dir(&dir)` in a loop retrying with `NEXT.fetch_add(1, Ordering::Relaxed)` on `ErrorKind::AlreadyExists`. `mkdir(2)` atomically guarantees the leaf did not already exist (as a directory or symlink), so `Home::drop` can only ever remove a folder this test created.

## Check summary

- **1. Every folder removed (pass, panic, default threads, `--test-threads=1`, killed child processes):** Pass. Every folder is created in `Home::new()` (40 per Linux run across `Terminal::open`, the 3 direct `Pty::spawn` sites, and `terminal_of_a_killed_daemon`). On pass and on panic (including panic inside `Terminal::open` or `terminal_of_a_killed_daemon`), the owning `Home` is dropped in the parent test process. The killed daemon helper (`run_as_daemon_helper`) borrows the parent's folder via `ATRIUM_PTY_DAEMON_HOME` (`owned: false`) and creates no folder of its own; the `setsid` helper (`ATRIUM_PTY_SETSID_HELPER`) returns/loops before creating any `Home`.
- **2. Drop order and assertion strength:** Pass. `Terminal` places `_home: Home` last so `pty`, `reader`, and `writer` drop first; `KillOnDrop::drop` sends `SIGKILL` before its `Option<Home>` field drops; `Home::drop` waits up to `HOME_WAIT` (10 s) for `live_members(sid)` to empty before removing the folder. In `s10_non_reading_shell_doesnt_block_output`, `second.home.sid` is set and `pty` is dropped before `second` drops. In `s10_close_hangs_up_before_killing` and `the_shell_leads_its_session_with_the_given_environment_and_folder`, `terminal` stays alive across all reads of `home`. No assertion was removed or weakened; waiting for `live_members` in `Home::drop` cannot hang (bounded at 10 s) or make a failing test pass (`Home::drop` signals nothing).
- **3. Cannot touch a folder the test didn't make:** Open — see Finding 1. (`Home::borrowed` never deletes because `owned == false`, and `missing.cwd.push("missing")` only mutates `Spec.spec.cwd`, not `Spec.home.dir`.)
- **4. Handoff Round 14 accuracy:** Accurate. Diff scope, mechanism, 40-folder Linux count, `m2s1_supervise.rs` / `src/pty.rs` (`FakeProc::drop`) / `src/lifecycle.rs` notes, and verification counts all match the tree and my test runs (minor note: Round 14's test summary omits mentioning the 8 pre-existing ignored tests in `m2s1_daemon_peer`).

## What I ran

Toolchain `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, offline/locked, worktree clean before and after (`git status --short` empty).

- `cargo fmt --all -- --check`: **passed**.
- `cargo clippy --locked --offline -p atrium-host --all-targets -- -D warnings`: **passed** (0 code warnings; default `target/debug` emitted a pre-existing rustc corrupt incremental artifact warning from an earlier outage).
- `cargo test --locked --offline -p atrium-host` (default `target/`): **failed to link/compile** due to a pre-existing corrupt 0-byte `target/debug/deps/libatrium_host-5d7cb82bdde4a7ad.rlib` from the earlier outage (`E0786`). Default `target/tmp` had 840 pre-existing `pty-*` entries from Dec 15 before and 840 after (unchanged).
- Using the existing clean `--target-dir target/r14` (same as Round 14; `target/r14/tmp` had **0** entries before):
  - `cargo clippy --locked --offline --target-dir target/r14 -p atrium-host --all-targets -- -D warnings`: **passed** (0 warnings).
  - `cargo test --locked --offline --target-dir target/r14 -p atrium-host`: **passed** (**157 passed, 0 failed, 8 ignored** — lib 81, `adversarial_supervise` 9, `lifecycle` 5, `m2s1_daemon_peer` 0 passed / 8 ignored, `m2s1_daemon_peer_hostile_macos` 0, `m2s1_pty` 25, `m2s1_supervise` 3, `peer` 3, `supervise` 31, doc-tests 0). `target/r14/tmp` after: **0 entries**.
  - `cargo test --locked --offline --target-dir target/r14 -p atrium-host --test m2s1_pty -- --test-threads=1`: **passed** (25 passed, 0 failed). `target/r14/tmp` after: **0 entries**.
- Policy note: `env` was denied by the worker allowlist (did not work around it); `grep` with `|` inside quotes was rejected by the pre-tool parser and replaced with `git grep -e`.

## What I only read

- `docs/agents/reviews/M2S1-04-pty-round9.md`, `docs/agents/handoffs/M2S1-04-pty.md` (including Round 14), `git diff ba4c285e..5b35f266`, all of `crates/atrium-host/tests/m2s1_pty.rs`, `Pty::drop` and `FakeProc` in `crates/atrium-host/src/pty.rs`, `crates/atrium-host/tests/m2s1_supervise.rs`, and temp-dir usage in `crates/atrium-host/src/lifecycle.rs`.
- Panic-path cleanup (scratch copy with injected panics), pre-fix 40-folder leakage measurement, and native macOS execution were verified by code inspection only (not executed).
