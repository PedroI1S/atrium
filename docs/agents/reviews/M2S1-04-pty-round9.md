# M2S1-04-pty review, round 9

**Reviewer:** GPT-6.1 Sol via Codex (cross-provider; the rework is Claude Sonnet's), read-only

**Verdict: approve**

Reviewed `8fd4ce1e..79a004e1`. **Zero open findings.** Both round-8 Low findings are closed.

1. **F1 resolved.** The group-leader-only `signal_member` mutant failed the close test **3/3**, returning `Unverified` with the two non-leader background pipeline processes still alive. The unmutated scratch copy passed **3/3**. `disown -h -a` marks jobs against bash’s HUP forwarding without removing them from its job table or session. The stopped-state assertion, HUP-ignoring fixture, exact **9/7** member counts, and close test’s **≥6** process groups remain intact. The natural-exit test still checks that the HUP-ignoring job outlives the shell.

2. **F2 resolved.** Round 12 excludes the HUP trap from the root cause, labels the macOS explanation as a hypothesis, and correctly says “added.” Round 13 accurately describes the diff and mutant behavior. Its historical full-suite pass was not reproduced in this environment, as explained below.

3. **Waits and load.** No new unbounded wait or idle-machine dependency found. Prompt, stopped-state, membership and natural-exit polling have 20-second limits; cleanup has its existing deadlines. Existing short PTY writes and synchronous `ps` subprocess calls lack separate timeouts, so these are not absolute wall-clock guarantees.

**What I ran**

Toolchain **1.99.1**, `CARGO_BUILD_JOBS=8`, and worktree `CARGO_TARGET_DIR=target/after-outage`; Cargo builds/tests used `--offline`.

- `cargo fmt --all -- --check`: passed.
- `cargo clippy --offline -p atrium-host --all-targets -- -D warnings`: passed.
- `cargo test --offline -p atrium-host`: failed in unchanged lifecycle test `secure_dir_creates_0700_and_refuses_symlink_0755_and_other_owner`. It expects `/usr` ownership UID **0**; this environment reports **65534**.
- Repeated with `--no-fail-fast`: **156 passed, 1 failed, 8 ignored**. All **25 PTY tests passed**.
- Both requested S10 tests, 20 repetitions each: **40/40 passed**.
- Scratch-copy baseline and mutant checks described above; diff whitespace and clean-worktree checks passed.

**What I only read**

The brief, worker rules, contract S10, round-8 review, handoff Rounds 12–13, relevant test history, and production cleanup/signalling code. Native macOS behavior and historical CI results were not executed or independently verified.

No tracked files changed; no commits, pushes or comments. Mutant survivors were killed only after matching their scratch-copy paths. No scratch-path processes remain.

## Note (orchestrator)
The one failing test needs `/usr` to belong to uid 0. Codex's sandbox runs in a user namespace that shows it as 65534. On the host it passed (157 passed, handoff Round 13), and it passes in CI on Linux and macOS at `79a004e1`.
