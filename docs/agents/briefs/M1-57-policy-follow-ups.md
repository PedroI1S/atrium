# M1-57-policy-follow-ups: the policy items left after M1-52 (D-208, D-210, D-220)

Model: Claude Opus 5.5, as a Claude Code subagent on rodrigo's machine · Reviewer: Gemini 4 Neon `xhigh`, read-only (cross-provider)
Go: D-221 (rodrigo) · Branch: `agent/opus/M1-57-policy-follow-ups`, from `dev` · Worktree: `../atrium-wt/M1-57-policy-follow-ups` · Merges into `dev` only with the driver's ok

## Read first
- Contract `docs/contracts/m1-policy-rev4.md`, especially §2 (including **"A directory change always asks (D-218)"**), §3, §5, §8.
- `docs/agents/decisions.md`: D-208, D-209, D-210, D-212, D-213, D-218, D-219, D-220.
- `docs/agents/reviews/M1-52-gate-policy-bypasses-round25.md` (findings 1–4 with their lines and fixes) and `-round24.md`.
- `docs/agents/handoffs/M1-52-gate-policy-bypasses.md`: sections "Round 24 rework (D-218)" ("For the driver") and "Round 25 rework (D-219)".

## Goal (four items, all in M1-52's former paths)
1. **D-220: Neon round 25's four fixes**, as Neon gives them: no `CAP` on `-…C…` short-option clusters and a `--chdir`/`--c` window for attached `-S` payloads in `text_changes_dir`; join `\<newline>` continuations in the scan; apply the D-219 token check to **every unit `dev`'s lexer produces** (`seg.argv` and `eff`, so `printf`/`echo -e`-decoded payloads count); fold U+017F `ſ` → `s` as CR-19 does. Every concrete line of findings 1–4 becomes a row: a non-rememberable Ask (or HardDeny) in every setting.
2. **Round 24's Unread lines without a directory change** (handoff "For the driver"): `cat $PWD/sshl/id_rsa`, `rm -rf $PWD/link/x`, `~+`/`$HOME` before a path through a link, `eval 'rm -rf olink/d*'`, `eval 'rg secret link'`. Make `dev`'s best-effort pass resolve those (cwd-dependent words and `eval` payload paths through links), so they are HardDeny in every setting. If one can't be done in a contained way, stop that item and say why in the handoff.
3. **D-208:** make `dev`'s deep-`cd` cost linear (read D-208 for the case and the measurement).
4. **D-210:** `grep '~/.npmrc' f` must not be HardDeny credential-read: a pattern operand is not a candidate path (§6, §11 item 9). Keep every real `grep` file operand checked.

## Owned paths
- `crates/atrium-core/src/policy/` except `ledger.rs`; policy tests in `crates/atrium-core/tests/` (add `m1_57_follow_ups.rs`); the handoff `docs/agents/handoffs/M1-57-policy-follow-ups.md`.
- Not yours: the contract, `atrium-protocol`, the daemon, adapters, app.

## Rules
- `docs/agents/README.md`; **never write test data or scripts containing test lines through a shell heredoc** (use the file tools; M1-52's writer broke this three times).
- Tests first: every new row must fail on the branch point, then pass. No budget or limit loosening. Existing expectations change only where an item requires it, citing the decision.
- Toolchain 1.99.1 (pinned). Use `CARGO_TARGET_DIR=/home/rodrigo/.t57 CARGO_BUILD_JOBS=8`; run the budget tests (`r4_f1_f2`, `r9_f4`, `r10_f3`, `r11_f5`) also with `CARGO_TARGET_DIR=/home/rodrigo/atrium/target` after `cargo clean -p atrium-core` (their headroom depends on the path length).
- You may run `cargo fmt --all`, `cargo check/clippy/test -p atrium-core` (D-211). Not the workspace.
- Commit on your branch (`M1-57: …`); never push or merge. Finish with the handoff (per item: what changed, rows, which failed before) and a short report.
