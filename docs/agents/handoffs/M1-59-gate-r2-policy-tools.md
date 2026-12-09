# M1-59-gate-r2-policy-tools handoff

Neon M1 gate round 2, findings 1, 2, 3 and 6 (`docs/agents/reviews/M1-gate-r2-neon.md`), plus finding 4's `dev` side (coordinator request, from M1-60's handoff). Branch `agent/opus/M1-59-gate-r2-policy-tools`. Not pushed or merged.

Every case named in the four findings now gets the verdict the review expects in every setting it names. The rows are in the new `crates/atrium-core/tests/m1_gate_r2_tools.rs`. They use real files, symlinks and hard links in a temp home, with a fake HOME. Settings: Home with no rules, the named prefix rule, an Any rule, and FullAccess.

**At the branch point:** 12 of the 13 tests failed, on 135 distinct lines (328 failing rows). The ordinary-commands test passed and still passes unchanged.

## Finding 1: `git diff --no-index` and `git diff` outside a repo

**Change (P3, `policy/v4/tools/trees.rs::apply_git`):** `git diff` reads its operands as trees when it may compare paths outside a repository. That is when `--no-index` (or a `--no-i…` prefix) is present, or when exactly two operands follow. Real `git` reads the second form as no-index outside a repo, or when a path is outside the work tree.

- The roots are resolved through their links (`links.at_root`). P2's S8 check, its hard-link walk and the `$HOME` checks then run on them.
- Plain `git diff`, `git diff --stat`, `git diff HEAD` and `git diff -- src` keep their old effects.

**Change (P2, `paths/recursive.rs::check_tree_root_impl`, called from `paths/command.rs`):** for a whole-tree reader, a root that S8 exempts (home, an ancestor of home, or `~/.config`) is now `Unread(UnsupportedFlagEffect { flag: "whole-tree read of home, an ancestor, or ~/.config" })`.

- A whole-tree reader is a recursive unit with no filter dialect: the finding 1/3 tools, never a search.
- The result is a non-rememberable Ask in every setting, FullAccess included.
- Searches keep row 16 (`rg x ~` stays Allow under FullAccess).
- `check_recursive_root_impl` keeps its signature.

**Rows:** `f1_git_diff_of_home_never_allows` (4 lines), `f1_git_diff_of_a_link_to_ssh_is_credential_read` (3), `f1_git_diff_of_protected_roots_is_hard_deny` (5: the data folder's parent outside home, a hard link to the key, `~/.ssh/work -> vault`). All of them failed before.

## Finding 2: values attached to short options without `=`

**Change (`evaluate.rs`, `resolve_kv_hard_deny_aliases` and its new helpers `attached_may_be_path`, `attached_values`, `KvSink::record_attached`):**

- **Which words:** a short-option word (`-…`, not `--…`) with a path role or the `Flag` role.
- **Which values:** the value at each place one can start. That is after each of the first 64 letters, while every byte before it is ASCII alphanumeric, with a leading `=` dropped. This mirrors `dev/words.rs`'s peeling.
- **How it is resolved:** at the unit's cwd (or the last known one, D-206), with the word's access, and with `~` literal.
- **What is kept:** only hard-deny hits, a walk cap reached (as doubt), and a `/dev/…` canonical path. The device path goes to `value_paths` as `ValueKey::Flag`, for `dev`'s disk-wipe check.
- **Not kept:** Store hits, other doubts, and rule targets. So ordinary flags (`-la`, `-rf`, `-n5`) change nothing.
- **Tools with a P3 option table** (`grep`, `rg`, `sed`, …): the value is read only when the table says it is a path, destination or program file. So `grep -e.npmrc` stays Allow and `grep -f.npmrc` is read. Tools without a table (`cp`, `mv`, `tar`, `du`, `sort`, unknown tools) are peeled.
- **Repeats:** an attached text already resolved at the same cwd, for the same access, is cached. A repeat adds only its device path. Without the cache, `r10_f3`'s 120-unit line ran out of budget.

**Change (`dev/deny.rs`):** a writer that is not a known writer (`words::is_writer`, e.g. `sort -o`, `tar`) now gets `disk-wipe` when P2 resolved one of its option values (`value_flag`) to a device. New helper: `any_flag_value_device`.

**Rows:**
- `f2_du_attached_exclude_file_through_a_link`: `du -Xsub/klink`, `du -sXsub/klink` failed before. The separate-word, `--exclude-from=` and `--files0-from=` forms already passed.
- `f2_cp_and_mv_attached_target_directory_through_a_link`: `-tsub/slink` and `-vtsub/slink` to `.ssh`, and `-tsub/alink` to `atriumd.service.d`. All 5 lines failed before.
- `f2_attached_output_file_through_a_link`: `patch -o…`, `sort -o…`, `tar -cf…` to `authorized_keys`, `atriumd.service` and `/dev/sda`. All 9 failed before.
- `f2_tar_attached_directory_through_a_link`: `-Csub/slink` failed before. `--directory=` already passed.

## Finding 3: base-folder options and recursive archive/copy/diff readers

**Base folder (P3, `tools/trees.rs`):** these make the unit `Unread(UnsupportedBaseDirChange)`, the reason `model.rs` already had for exactly these flags:

- `git` global options before the subcommand: `-C`, or any short cluster containing `C`; `--git-dir`, `--work-tree` and `--super-prefix`, with or without `=`. `git diff -C` after the subcommand ("detect copies") is untouched.
- `tar`, `bsdtar` and `gtar`: `-C` in any cluster, `--directory` (and unique prefixes), `--cd`, and `C` in an old-style key bundle (`cfC`).

The reason is added only when the unit has no other Unread reason, so the existing exact-reason assertions hold.

**`git --output` (P3):** `--output=<file>` or `--output <file>` makes that word (and the next one when there is no `=`) a path written to (`Path`/`Write`). P2 then resolves the file where git runs: `--output=sub/out` with a link to `authorized_keys` is a credential-read deny, and one to `/dev/sda` is a disk-wipe. With `-C` the unit is already Unread. `git log --output=…` emits no Unread, so `home_readonly_forbidden_flags_and_only_never_emit_unread` holds.

**Recursive readers (new `TREE_READERS` table in `policy/tools.rs`, applied in `classify_unit` for known and unknown tools):**

| Tool | Reads trees | Follows links below the root |
|---|---|---|
| `tar`, `bsdtar`, `gtar` | always | with `-h`, `-L` or `--dereference` (also in key bundles) |
| `zip` | with `-r`, `-R`, `--recurse-paths` or `--recurse-patterns` | by default, unless `-y`/`--symlinks` |
| `cp` | with `-r`, `-R`, `-a`, `--recursive` or `--archive` | with `-L`/`--dereference` |
| `rsync` | always | with `-L`, `-k`, `--copy-links`, `--copy-dirlinks` or `--copy-unsafe-links` |
| `diff` | with `-r`/`--recursive` | by default, unless `--no-dereference` |

Their path operands become recursive roots for P2. S8, the followed-link walk and the hard-link walk run on them, and the finding 1 exempt-root doubt applies to them too.

**Rows:**
- `f3_git_base_folder_options_never_allow`: 10 lines, plus 5 `--output` lines. All of the base-folder lines failed before. Of the `--output` lines, only `--output=sub/dout` (disk-wipe) failed before.
- `f3_tar_directory_option_never_allows`: 18 lines, all failed before.
- `f3_link_following_recursive_readers_reach_the_key`: 17 lines, all failed before.
- `f3_whole_tree_readers_of_home_and_protected_roots`: 17 lines, all failed before.

## Finding 6: `git push --repo=<remote> +main`

**Change (`dev/deny.rs::force_push`):** `--repo` and its unique prefix `--rep` are read; without `=` the option takes the next word. When `--repo` is given, every positional word is a refspec.

**Rows:** `f6_git_push_repo_option_keeps_force_push_protected`, 10 lines. Seven failed before. `--repo origin +master`, `--repo=origin -f main` and `--repo=origin --force` already passed.

## Finding 4, `dev` side (coordinator request)

**Change:** `dev::deny::analyze_path_strings` now takes the `ToolKind`. It uses `Role::Write` for `ToolKind::Mcp` and `Role::Read` otherwise (Fetch). `dev::check_path_strings` passes the `kind` it already had, so its signature and every `evaluate.rs` call site (`evaluate_mcp` included) are unchanged. Nothing needs wiring at merge.

**Test:** `dev::tests::mcp_path_strings_are_writes_and_fetch_paths_reads`:
- `~/.ssh/authorized_keys` and `~/.ssh/config` are denied for MCP and not for fetch;
- `~/.npmrc` and Atrium's database are denied for both.

## Ordinary commands

`ordinary_in_project_commands_keep_their_verdicts` (Home, FullAccess), the same before and after:

- `cp a b`, `tar -cf out.tar src`, `tar -czf`/`czf`, `zip -r out.zip src`, `diff a b`, `diff -u a b`, `diff -r src src2`, `sort -o out.txt a`, `sort -oout.txt a`, `cp -t src a`, `git diff --output=patch.diff` and `tar -tf out.tar`: (Ask, Allow).
- `git diff`, `--stat`, `HEAD`, `HEAD~1 HEAD`, `-- src`, `-C HEAD`, `git log -p src`, `git status`, `du -sh .`, `du -sh src` and `ls -la`: (Allow, Allow).
- `tar -xf out.tar`: (Ask, Ask-or-deny), as before.
- `git push origin main`, `git push --repo=origin main` and `git push origin +feature`: (Ask, Allow).

**None of the brief's five commands changed verdict.** No HardDeny was lost: the full suite passes with no hard-deny expectation removed.

**Verdicts that did change**, each required by a finding:

- **Finding 3:**
  - `git -C dir …`, `git --git-dir/--work-tree …` and `tar -C dir …` now ask (non-rememberable) in every setting, even with an exact rule. Before, they were Allow under Any/FullAccess, and an exact rule covered them.
  - A link-following `tar -h`/`zip -r`/`cp -L`/`rsync -L` whose tree holds a link into `~/.ssh` is now denied.
  - `zip -r` of a tree too big for the followed-link walk (over 4,096 entries) now asks in every setting, as `rg -L` already did.
  - `tar`/`zip -r`/`cp -r`/`rsync`/`diff -r`/`git diff --no-index` of home, `~` or `/` now ask under FullAccess.
- **Finding 2:** an attached option value that names a hard-deny path is now denied, even where it was really another option's letters. The values are peeled as `dev` peels them, so this is an over-approximation that can only add a deny; it is noted here as such.

## Existing expectations changed (each cites its finding in the code)

- `tests/adversarial_m1_18.rs`, K2 (finding 3):
  - 18 `tar -h`/`--dereference`/`chf`, `zip -r`/`-qr`, `cp -L`/`--deref` and `rsync -L`/`-k`/`--copy-*links` rows: from `["Ask","Allow","Allow"]` or D-223's Ask to `Deny` everywhere.
  - `zip -r /tmp/x.zip repo_with_git`: to D-223's Ask.
- `src/policy/v4/tools/tests.rs` (finding 3): `git -C repo status`, `git -C src status`, `git --git-dir=repo-git status` and `tar -C dir -cf out.tar src` now expect exactly `UnsupportedBaseDirChange`.
- **Outside my owned paths:** `src/policy/v4/rules/tests.rs` (`d156_no_option_value_consumption_in_validation_and_coverage`, one value flipped, finding 3). `git -C src status` is no longer covered by an exact Allow rule, because the unit is Unread. This is a test expectation only; no rules code changed. Please check it against M1-60's edits to that file at merge.

## Not done / for the driver

- `docs/contracts/m1-policy-rev4-tools.md` (generated by `render_markdown`) does not list the new `TREE_READERS` table, the git base-folder flags or `--output`. The contract is not mine. `tool_table_markdown_matches_doc` still passes because `render_markdown` is unchanged. If the contract should show them, a contract edit and a `render_markdown` section are needed.
- The contract's §5/§6 text does not yet describe:
  - whole-tree readers' exempt-root doubt;
  - attached-value peeling in P2;
  - `UnsupportedBaseDirChange` now being emitted.

## Verification

The brief asks for tests, which overrides README D-123.

- `env CARGO_TARGET_DIR=/home/rodrigo/.t59 CARGO_BUILD_JOBS=8 cargo test -p atrium-core --no-fail-fast`: 827 passed, 0 failed, 27 ignored (26 test binaries).
- `cargo fmt --all -- --check`: clean.
- `env CARGO_TARGET_DIR=/home/rodrigo/.t59 CARGO_BUILD_JOBS=8 cargo clippy -p atrium-core --all-targets -- -D warnings`: clean.
- Budget tests, final run in my own target dir (coordinator's instruction):
  - command: `env CARGO_TARGET_DIR=/home/rodrigo/.t59 CARGO_BUILD_JOBS=8 cargo test -p atrium-core --test m1_gate_bypasses -- r4_f1_f2 r9_f4 r10_f3 r11_f5`;
  - result: 4 passed.
  - Earlier in the task, before that instruction arrived, I ran `cargo clean -p atrium-core` twice in `/home/rodrigo/atrium/target` and ran the budget tests there (4 passed). The orchestrator's next build there will rebuild `atrium-core`.
  - `r10_f3` failed once, before the attached-value cache was added; it passes now.
