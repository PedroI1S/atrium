# M1-62-gate-r3-policy-tools: M1 gate round 3, tool rows and closed option lists everywhere (Neon r3 1, 2, 3, 5, 6, 7)

Model: Claude Opus 5.5, Claude Code subagent on rodrigo's machine · Reviewer: Gemini 4 Neon `xhigh` via agy, read-only (cross-provider)
Go: D-233 (orchestrator under D-226) · Branch: `agent/opus/M1-62-gate-r3-policy-tools`, from `dev` · Worktree: `../atrium-wt/M1-62-gate-r3-policy-tools` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/agents/reviews/M1-gate-r3-neon.md`, findings **1, 2, 3, 5, 6 and 7**.
- `docs/agents/decisions.md` D-223, D-225, D-230, D-231 and D-233.
- The M1-59 handoff (`docs/agents/handoffs/M1-59-gate-r2-policy-tools.md`): its audit table and `options.rs` design.

## Goal
1. **Patch files (finding 1):** `patch` and `git apply`/`am` are `DerivedDestinations`, so they are a non-rememberable Ask. HardDeny checks on explicit operands (`-i`, `-o`, `-r`, the patch file) still run. Make `git restore`/`switch`/`worktree`/`checkout` correct under the closed world (3).
2. **`cp` into a directory, and link targets (finding 2):**
   - When `cp`'s destination is an existing directory, or `-t` is given, or there are more than 2 operands, each `<dest>/<basename(src)>` is resolved as a Write. Otherwise `cp` into a directory is `DerivedDestinations`; pick the sound one.
   - `cp -s` leaves the list.
   - `ln -s` relative targets resolve against the link's parent directory. If that is unknown, or `-r` is used, the unit is Unread.
   - `dev` must see the same target.
3. **Closed world (D-233):**
   - Every program row in `TOOLS` and every `git` subcommand gets a closed list of portable, inert options; anything else is Unread. A git subcommand without a row is Unread.
   - Specifically: `git grep` reads recursively (finding 3), with `--no-index` modeled or Unread. `git log`/`git show` take `--ext-diff`/`--textconv` as code runners or Unread (finding 5).
   - `git archive -o`, `curl -o`/`--output` and `wget -O`/`--output-document` are known writers, so device and link checks run on separate-word values (finding 6).
   - `--recurse-submodules` on push is `=`-only (finding 7). Check every `PARSE_OPT_OPTARG` option the same way.
4. **No verdict from `dev` @ `e4df8b6` may be lost**, apart from ordinary commands that now ask under D-233. List those in the handoff.

## Owned paths
- `crates/atrium-core/src/policy/tools.rs`.
- `crates/atrium-core/src/policy/v4/tools/**`, `policy/v4/paths/command.rs`, `policy/v4/evaluate/dev/**`, and the command parts of `policy/v4/evaluate.rs`. Not the MCP parts: M1-63 owns those.
- New test files under `crates/atrium-core/tests/` (`m1_gate_r3_tools.rs`). Change existing test rows only when D-233 requires it, and list each one.
- The handoff `docs/agents/handoffs/M1-62-gate-r3-policy-tools.md`, which includes the audit table: one line per row and per option.

## Rules
- `docs/agents/README.md`. Never write test data or scripts through a shell heredoc, `python3 -c` or `sh -c`: use the file tools.
- **Tests first.** Every finding case becomes a row that fails on the branch point, then passes.
- **Toolchain 1.99.1.** Use your own target dir of at least 28 characters (`CARGO_TARGET_DIR=/home/rodrigo/.t62-target-dir-x`) with `CARGO_BUILD_JOBS=8`. Never build in, or `cargo clean`, `/home/rodrigo/atrium/target`. The 4 budget tests (`r4_f1_f2`, `r9_f4`, `r10_f3`, `r11_f5`) must pass there, and budgets are never loosened.
- You may run `cargo fmt --all` and `cargo check/clippy/test -p atrium-core`.
- Commit on your branch (`M1-62: …`). Never push or merge. Finish with the handoff and a short report.
