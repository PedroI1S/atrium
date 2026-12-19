# M2S1-07a: daemon workspaces, worktrees, git, checks and recovery

Model: GPT-6.3 Astra via Codex, effort `high` (D-R001: processes, git state and many contract promises) · Reviewer: Claude Opus 5.5 or Gemini 4 Neon, read-only
Issue: #9 · Go: rodrigo, 2026-12-19 · Branch: `agent/astra/M2S1-07a-daemon-workspaces`, from `dev` · Worktree: `../atrium-wt/M2S1-07a-daemon-workspaces`

## Read first
- `docs/contracts/m2-stage1.md`, the specification: §1, §2, §3 (3.1 to 3.7), §4 (S1 to S9, S12 to S15, S18), §5's limits, and **M2S1-07a** in §8. This brief adds only what the contract leaves open.
- `docs/contracts/m1.md` §5 (start, stop, recovery), and the daemon as it is: `lib.rs`, `commands.rs`, `sessions.rs`, `hub.rs`, `upkeep.rs`, `conn.rs`.
- The public interfaces and handoffs of what you wire together: `atrium-git` (`docs/agents/handoffs/M2S1-02-git.md`), `atrium-checks` (`M2S1-03-checks.md`), `WorkspaceStore` in `atrium-core` (`M2S1-05-store.md`), the policy's workspace fields (`M2S1-06-policy.md`), attention (`M2S1-08-attention.md`), and `atrium_host::supervise`.
- `docs/agents/README.md`, the rules for workers.

## Goal
Every numbered requirement of **M2S1-07a** in §8, and every §4 promise that the owned paths implement, each with that promise's **Test** through the daemon's socket. All 43 `M2S1-07a` stubs are implemented and un-ignored at the end.

## Owned paths
- `crates/atrium-daemon/src/{workspaces,worktrees,git_ops,checks,blocks}.rs` and `sessions.rs`; private submodules under folders of those names are fine
- `crates/atrium-daemon/src/hub.rs`: what posts and streams the new updates and notifications
- `crates/atrium-daemon/src/commands.rs`: only this task's arms, and `is_slow` for this task's commands
- `crates/atrium-daemon/src/lib.rs`: only the smallest wiring. One field of `Inner` that holds this task's state, its construction, and one call when the daemon stops. The bounds on refused connections there are another task's (#46)
- `crates/atrium-daemon/tests/m2s1_{workspaces,worktrees,git,checks,sessions,recovery}.rs`, and a shared helper module `crates/atrium-daemon/tests/m2s1_support/`
- `docs/agents/handoffs/M2S1-07a-daemon-workspaces.md`

Not yours, even if it would help: `server.rs`, `conn.rs`, `codec.rs`, `streams.rs`, `terminals.rs` (M2S1-07b, #44 and #46 change them), every other crate, every `Cargo.toml` and `Cargo.lock`, and the contract. If you need a change there, stop on that point and write it in the handoff with the evidence. Existing tests don't change, unless one asserts that a command is "not implemented": say which.

## Stages
The task is done in three stages on one branch. Each ends with its stubs passing, clippy clean, and the handoff up to date. Do only the stage that your prompt names.

- **A, the foundation:** the task's state in `Inner`; the `ProcessRecorder` over the store; the root write locks; blocks (S13) and what they stop, as one place that every other part asks; workspaces, roots, config and trust (`workspaces.rs`); `SubscribeWorkspaces`; discovery; recovery in the order of requirement 6, with the parts that B and C add to it behind clear functions. Stubs: `m2s1_workspaces.rs` except those that need a check run, and the rows of `m2s1_recovery.rs` that need neither a worktree operation nor a check run.
- **B, worktrees and git:** `worktrees.rs`, `git_ops.rs`, previews, long operations, recovery of both. Stubs: `m2s1_worktrees.rs`, `m2s1_git.rs`, and their recovery rows.
- **C, checks and sessions:** `checks.rs`, `sessions.rs`, `start_in`, automatic runs, the inbox and the notification, recovery of runs and logs. Stubs: `m2s1_checks.rs`, `m2s1_sessions.rs`, and the remaining rows.

B and C may be written at the same time in two worktrees, so A must leave them what they share: the state, the recorder, the locks, the block checks, how an update is stored and then published, and the test helpers. A says in the handoff how to use each.

## Notes
- **Persist, then publish, then act.** An update reaches the hub only after the store has it, in the store's order. A command whose store write fails changes nothing that a client can see.
- **Blocks are asked in one place,** right before a process starts and under the lock that the write holds, not only when the command arrives.
- **The root write lock** is held until the git future has ended. To stop one, cancel its token and await it (§3.5). Never drop it.
- **Nothing reads repository content without a user action** (S9). At start, in discovery and in recovery, only the methods marked automatic-safe.
- **Long operations** answer at once. Their task owns the result: a client that leaves changes nothing, and a daemon that stops ends them within its bounds and stores an honest outcome.
- **`start_in`** gets only the location today; the arm in `commands.rs` drops `agent` and `message`. Change its signature.
- **Terminals** come with M2S1-07b. Process rows of terminals are still yours at start (`kill_recorded_session`), and terminal records count for the removal rules.
- **Where the contract is silent,** take the stricter reading, and list it under "Decisions" in the handoff.

## Rules
- **Tests first.** Un-ignore a stub as you implement it. Never weaken or rename one. Add tests for the promises that have none. Each safety promise has a test that fails when its check is removed: put the defect back once, in a copy, and see it fail.
- Tests use temporary folders, a fake `HOME`, and a private git configuration (no global or system config). Never the real home, credentials, sockets or repositories of this machine. No network: remotes are `file://` repositories. A test removes what it made, also when it fails.
- No test depends on an idle machine: wait for an event with a generous limit, never for a fixed time.
- Never write files, scripts or test data through a shell heredoc, `python3 -c`, `sh -c` or `sed -i`: use your file tools. Kill only processes you started, by pid or by path, never by name.
- Toolchain 1.99.1, `--offline --locked`. Build in this worktree's own `target/` (`CARGO_TARGET_DIR=target`) with `CARGO_BUILD_JOBS=8`. You may run `cargo fmt --all`, and `cargo check`, `clippy` and `test` for `atrium-daemon`, in the foreground and bounded in time; at most 6 copies of a suite at once.
- Codex's sandbox can't write git metadata: don't commit (the orchestrator does). Never push or merge. Git in a test's own temporary repository is fine.
- git 2.39 isn't installed here. Don't download it; the handoff lists what still needs a run there.
- `docs/agents/README.md` rule 4 (no test runs) doesn't apply on this machine (D-211).

## Done
- Clippy passes with `-D warnings`, all tests of `atrium-daemon` pass, and no process or folder is left behind.
- The handoff says what is done and what isn't, which test covers which requirement and promise, the decisions, the exact counts, and what still has to run on macOS or git 2.39.
- Final message: at most 12 lines.
