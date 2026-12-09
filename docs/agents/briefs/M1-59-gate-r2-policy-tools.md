# M1-59-gate-r2-policy-tools: M1 gate round 2, the tool-model bypasses (Neon 1, 2, 3, 6)

Model: Claude Opus 5.5, Claude Code subagent on rodrigo's machine · Reviewer: Gemini 4 Neon `xhigh`, read-only (cross-provider)
Go: D-229 (orchestrator under D-226) · Branch: `agent/opus/M1-59-gate-r2-policy-tools`, from `dev` · Worktree: `../atrium-wt/M1-59-gate-r2-policy-tools` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/agents/reviews/M1-gate-r2-neon.md`: findings **1, 2, 3 and 6**, with their cases, places and fixes. The other findings belong to M1-60 and M1-61.
- `docs/contracts/m1-policy-rev4.md` §1, §2 (D-218, D-223/D-225), §4–§6, §8; `docs/agents/decisions.md` D-218 to D-225.

## Goal
Make every concrete case in findings 1, 2, 3 and 6 reach the verdict the review expects, in every setting it names (Home with no rules, the named rules, Any, FullAccess):
1. **`git diff --no-index` and `git diff` outside a repository:** a directory operand is a recursive read, so S8, followed links, hard links and the `$HOME` checks run on it. Choosing `--no-index` (or "no repository") as Unread is fine if it keeps the review's expected verdicts.
2. **Attached short path-valued options with no `=`:** `-t<dir>`, `-o<path>`, `-f<path>`, `-C<dir>`, `-X<path>` and others like them. Resolve the attached value as a path in P2 and in `dev` (links, device writes, `atrium-self`, credentials), mirroring `dev/words.rs`'s bounded suffix peeling. For `du`/`wc`, treat `-X`/`--exclude-from`/`--files0-from` as path reads.
3. **Directory-changing tool options and recursive readers:**
   - `git -C`, `git --work-tree`/`--git-dir`, `git --output`, and `tar -C`/`--directory` (including old-style bundles) are a directory change (D-218) or Unread.
   - `tar`, `bsdtar`, `gtar`, `zip -r`, `cp -r/-R/-a`, `rsync` and `diff -r` are recursive reads. Followed links count with `-h`/`--dereference`/`-L`.
4. **`git push --repo=<remote> +main`** (and `--repo <remote>`, unique `--rep…` prefixes) is HardDeny `force-push-protected`.

## Owned paths
- `crates/atrium-core/src/policy/tools.rs`, `policy/v4/tools.rs` and `policy/v4/tools/**`, `policy/v4/paths/**`, `policy/v4/evaluate/dev/**`, `policy/v4/evaluate/dir_scan.rs`.
- In `policy/v4/evaluate.rs`, only `resolve_kv_hard_deny_aliases` and what it calls; M1-60 owns the rest of that file and `rules.rs`.
- The new test file `crates/atrium-core/tests/m1_gate_r2_tools.rs`, and the handoff `docs/agents/handoffs/M1-59-gate-r2-policy-tools.md`.
- **Not yours:** the contract, `rules.rs`, the rest of `evaluate.rs`, the daemon, the adapters, the app. If a fix needs one of them, stop and say so in the handoff.

## Rules
- `docs/agents/README.md`. Never write test data or scripts through a shell heredoc, `python3 -c` or `sh -c`: use the file tools.
- **Tests first.** Every case in your four findings becomes a row that fails on the branch point, then passes. Use real files and links in a temp dir, as `m1_gate_bypasses.rs` does.
- Never loosen a budget or limit. Change an existing expectation only where a finding requires it, and cite it.
- **No HardDeny may be lost, and no ordinary in-project command may start asking.** Check `cp a b`, `tar -cf out.tar src` inside the project, `git diff` inside a repo, `diff a b` and `du -sh .`; say in the handoff which of them changed verdict, if any.
- **Toolchain 1.99.1.** Use `CARGO_TARGET_DIR=/home/rodrigo/.t59 CARGO_BUILD_JOBS=8`. Also run the budget tests (`r4_f1_f2`, `r9_f4`, `r10_f3`, `r11_f5`) with `CARGO_TARGET_DIR=/home/rodrigo/atrium/target` after `cargo clean -p atrium-core`.
- You may run `cargo fmt --all` and `cargo check/clippy/test -p atrium-core`, not the whole workspace.
- Commit on your branch (`M1-59: …`). Never push or merge. Finish with the handoff (per finding: what changed, its rows, which failed before) and a short report.
