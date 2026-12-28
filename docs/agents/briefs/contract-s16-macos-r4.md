# contract-s16-macos, round 4: Astra's review of S16's step 7

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon while `agy` has quota, else a fresh Claude Sonnet, read-only (D-P016)
Issue: #43 · PR #45 · Branch: `pedro/contract-s16-macos`, with `dev` at `bc0fc0c6` merged · Worktree: `../atrium-wt/contract-s16-macos`

## Goal
The contract for the daemon's identity on macOS answers all ten findings of GPT-6.3 Astra's review, so that #46 (M2S1-19), then #8 and #11, can be written from it without a guess.

The review is a comment on PR #45 (2026-12-19): `gh pr view 45 --json comments --jq '.comments[1].body'`. First save it unchanged as `docs/agents/reviews/contract-s16-macos-round4-astra.md`.

## Owned paths
- `docs/contracts/m2-stage1.md`: §2's rows for M2S1-07b, 09, 18 and 19, §3.5's items for S16, S16 and its Test, §5's limits for it, §8's rows and requirements for 07b, 18 and 19, Appendix C
- `docs/contracts/m1.md` §4, only where the review shows that the two contracts contradict each other
- `crates/atrium-host/src/peer.rs`: declarations and their comments, with stubs. No behaviour
- `docs/agents/handoffs/contract-s16-macos.md`, `docs/agents/reviews/contract-s16-macos-round4-astra.md`

## Read first
S16 and its Test, `docs/spikes/S16-macos-identity.md`, `docs/contracts/m1.md` §4, D-P014, and the code the review names, as it is on `dev` **now** (it was written against `a81aa87a`; #44, #57, #76, #78 and #82 have merged since): `crates/atrium-daemon/src/{server,main,lib}.rs`, `crates/atrium-client/src/{lib,connection}.rs`, `app/src-tauri/src/{bridge,upgrade}.rs`, `crates/atrium-host/src/{peer,process,supervise,pty}.rs`.

## What must hold
1. **Each finding is taken or refused with a reason** in a table in the handoff. Its suggested wording is a proposal: check it against the code first, and prefer the smaller rule that closes the hole.
2. **Finding 1** (the last user of the socket can change back): take the second look right before `Hello`, and claim no more than the checks show. What stays open is said in S16.
3. **Finding 2** (a started program can inherit a connection): the contract states the property and names who owns it, with exact paths. On macOS `accept` and `FD_CLOEXEC` are two steps, so say how it is met (for example one lock that both accept and spawn take, or a sweep of descriptors in the child), which spawn paths it covers, and which test forces the race. If the smallest honest answer is a task of its own before `MACOS_DAEMON_CHECK` is set, write that task's row and requirements, and I open the issue.
4. **Numbers:** every wait and bound that the findings call vague has one value in §5 or §8, and the client's limits are longer than the daemon's, with the sum written out.
5. **M2S1-19 stays small.** What only #11 or #8 needs goes to them, with the paths moved in §2. No two tasks own a path at the same time.
6. **No security or approval default changes** (D-013), and nothing gets weaker. If a finding can only be met by such a change, stop there and say so in the handoff.
7. The text stays plain and short: rules, not essays. The contract says what holds, the handoff why.

## Rules
Those for workers in `docs/agents/README.md`. Edit tools only, no push, no merge. `cargo fmt` and clippy on `atrium-host` for the stubs, with `CARGO_TARGET_DIR=/Users/pedro/.t-45 CARGO_BUILD_JOBS=2`; delete that folder when you finish. Small harmless experiments on this Mac are welcome where a claim about macOS decides something (a program of your own in a temp folder; no `sudo`, no real provider, no running Atrium).

## Done
The contract, the stubs and the handoff are committed. Final message: one line per finding, the tasks and paths that changed owner, and anything that needs Pedro.
