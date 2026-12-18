# S16-macos-identity: does S16's macOS daemon check work as written?

Issue: [PedroI1S/atrium#7](https://github.com/PedroI1S/atrium/issues/7) · Owner: Pedro
Model: Claude Opus 5.5 · Reviewer: Gemini 4 Neon `high`, read-only (cross-provider)
Go: Pedro, 2026-12-15 (security-sensitive, PLAN §8.7) · Branch: `agent/opus/S16-macos-identity`, from `dev` · Worktree: `../atrium-wt/S16-macos-identity`

## Why
On macOS, M2S1-18 makes the app check that the process behind the daemon's socket is its own `atriumd`. The contract describes that check in six steps that nobody has run yet. This spike runs them on a real Mac, so M2S1-18 is built on facts. It demonstrates the mechanism; it does not implement M2S1-18.

## Read first
- `docs/contracts/m2-stage1.md`: S16 in §4 (steps 1–6, the replaced binary, and S16's **Test**), S17's install layout, and in §8 the M2S1-18 requirements and the gate review plan.
- `docs/agents/README.md`, the rules for workers.
- `crates/atrium-host/src/peer.rs`, module `platform` for macOS: how M1 reads the audit token and calls Security. It is a reference. Don't edit it.

## Owned paths
- `spikes/s16-macos-identity/**`: its own workspace (an empty `[workspace]` in its `Cargo.toml`, as `spikes/m2s1-orchestrator` has), never a member of the root one.
- `docs/spikes/S16-macos-identity.md`: the report, with `## Verdict` first.
- `docs/agents/handoffs/S16-macos-identity.md` and this brief.

Nothing else. The contract isn't yours: write what it should say in the report.

## What to build
A small checker that runs steps 1–6 in order on a connected Unix socket and prints the result of each step, and a small peer program that stands in for `atriumd`. The checker needs a pause point between steps, so a case can change the peer at an exact moment.

## Cases
Each one states the expected result, the observed result, and the step that decided it.

1. **Sibling daemon**, in the development layout (`<dir>/atriumd`) and in the stable layout (`<root>/<40-hex>/Atrium.app/Contents/MacOS/atriumd`): accepted.
2. **Replaced binary**: the file at the same path is replaced by rename while the peer runs: refused at step 5. Also try overwriting it in place, and record what macOS does.
3. **Reused pid**: the peer exits and another process gets its pid between steps 3 and 5: refused. Make the reuse real, by starting and reaping short-lived processes one at a time until the pid comes round. Limit it to 300,000 starts or 15 minutes, whichever comes first. If it never comes round, say so; don't simulate it and call it real.
4. **Same pid, new program**: the peer calls `exec` between steps 2 and 6: refused.
5. **Wrong file facts**: a group-writable and a world-writable `atriumd`, and a symlink at the path: refused at step 4. A foreign-owned file needs root, so don't test it live; say so.
6. **Peer gone before step 1**, with a forked child still holding the socket, with and without the pid reused: record what the token describes.

## Questions the report must answer
- **Is `PROC_PIDUNIQIDENTIFIERINFO` public?** This Mac's SDK doesn't define it in `sys/proc_info.h`. Find its number and struct layout in Apple's published XNU source, cite the file and version, and check the returned size at run time. Say what the risk is of depending on it, and which macOS versions you can and can't speak for. The contract's minimum is 14.2.
- **When is the socket's audit token taken**: when the peer connects, or when the app asks? Does that leave a gap before step 2?
- **What does `SecCodeCopyPath` return** for `atriumd` inside `Atrium.app`: the program's path or the bundle's? Step 4 needs the program's. If it's the bundle's, name the call that gives the program's path through the same audit token.
- **Do the paths and file numbers in step 5 match** step 4's when the path goes through `/tmp`, `/var` or another link, and for a binary that is only ad-hoc signed?
- **Is the lowest-addressed file-backed executable region always the main program**, and not `dyld` or a shared library?

## Verdict
For each of steps 1–6: **works as written**, or **needs a change**, with the evidence and the exact replacement text for the contract. One step that needs a change means M2S1-18 waits for a `contract` issue, which the orchestrator opens.

## Rules
- Everything runs in a new temp folder made by the spike. Nothing touches `~/.atrium`, a running Atrium or its daemon, the real home folder, or any credential. No `sudo`, and no system setting changes.
- Only signal processes the spike started, through the handle it holds, never by a pid it read. The reused-pid case is the reason: that pid may belong to someone else.
- Use your file tools for test inputs, never a shell heredoc.
- This task may build and run **its own spike**: that is the deliverable, and it replaces README rule 4 here. Don't build or test the root workspace. Use `CARGO_TARGET_DIR` inside `spikes/s16-macos-identity/target` and don't commit it.
- `unsafe` is allowed in this spike only. Each block says why it is sound. New dependencies: only `libc`, unless the report explains why another one is needed.
- Reports contain no user names, home paths or machine identifiers. The repository is public.
- Commit on the branch (`S16: …`). Never push, open a pull request or merge.

## Done
- One command runs every case and exits non-zero if an expected result isn't met; the report gives it in a form that works in fish.
- The report has the verdict, the case table, the answers above, the macOS version and processor used, and what wasn't tested.
- `cargo fmt` and `cargo clippy -- -D warnings` pass for the spike, and no process or temp folder is left behind.
- The handoff note is committed.
