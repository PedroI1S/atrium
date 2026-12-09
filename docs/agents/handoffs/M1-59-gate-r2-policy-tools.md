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

## Round 2

Neon's round 1 review (`docs/agents/reviews/M1-59-gate-r2-policy-tools-round1.md`: 6 blockers, 3 majors, 1 nit) and D-230.

Tests came first. `tests/m1_gate_r2_tools.rs` has `r2_1` … `r2_9`, one per finding. All 9 fail on fee6e6d and pass now. The fee6e6d run used a fresh build of an extracted copy, in a scratch target dir.

### D-230: closed option lists

- **The table.** `policy/tools.rs` has `MODELED_OPTIONS`, one closed list per tool:
  - `tar`/`bsdtar`/`gtar`, `zip`, `unzip`, `diff`, `du`, `wc`, `cp`, `mv`, `ln`, `install`, `sort`, `patch`, `rsync`, `tree`;
  - `GIT_GLOBAL_OPTIONS` (exact names only, as git takes them), `GIT_DIFF_OPTIONS` and `GIT_PUSH_OPTIONS`.
- **Each option** has a short letter, a long name, or both, and an arity: none, required value, value only when attached, or "modeled but Unread" (`zip -R`).
- **Each value** has a kind:
  - text;
  - a path read, written, or read and written;
  - a destination folder;
  - a base folder: `tar -C`, `patch -d`, `git -C`/`--git-dir`/`--work-tree`/`--super-prefix`, which give `UnsupportedBaseDirChange`.
- **One reader for P3, P2 and `dev`:** `policy/v4/tools/options.rs`.
  - It handles clusters, attached values and `=` values, a value in the next word, `--`, tar key bundles (`tar cfC …`), and the git regions (global options, subcommand, then its list).
  - Long names take a unique prefix among the listed names, except git's global options.
- **P3** (`tools/trees.rs::apply_modeled` / `apply_git`) gives:
  - `UnknownFlag` for an unlisted option, an ambiguous abbreviation, or a value given to a flag that takes none;
  - `UnsupportedBaseDirChange` for a base folder;
  - `UnsupportedFlagEffect` for `zip -R`.

  It adds one reason only when the unit has none yet. A word that is a writing option's value (`sort -o out`) is also checked for writing.
- **P2** resolves a listed option's attached or `=` value exactly, with the access its kind gives, and keeps every record. **`dev`** counts a tool as a known writer when a listed option writes (finding 4).
- **On no list:**
  - tar: `-T`/`--files-from`, `-I`/`--use-compress-program`, `-F`, `--checkpoint-action`, `--to-command`, `--rsh-command`, `--rmt-command`, `--add-file`, `--remove-files`;
  - zip: `-@`, `-T`, `-m`;
  - `--files0-from` (du, wc, sort);
  - diff: `--from-file`/`--to-file`;
  - sort: `--compress-program`;
  - install: `--strip-program`;
  - rsync: `-e`/`--rsh`, `--rsync-path`, `--files-from`, `--filter`;
  - git push: `--exec`/`--receive-pack`;
  - git diff: `--ext-diff`.
- **`tree`'s row:** `-R` and `--output` are listed. The row's forbidden options are "writes, not Home-eligible", never Unread (`home_readonly_forbidden_flags_and_only_never_emit_unread`).

### Findings

1. **`git diff` with two or more operands** reads them as trees (`operands >= 2`; an option's value or a third pathspec counts).
2. **Link following in `diff` and `zip`.** `diff` always reads trees, and follows links unless D-230's reading proves `--no-dereference`. `zip` follows unless the reading proves `-y`/`--symlinks`.
   - "Proves" means: given as an option (not another option's value, not after `--`), with no unlisted option in the unit. This is the review's suggested fix. So:
     - `diff -r -x --no-dereference`, `-L --no-dereference`, `zip -r -n.py`, `-x -y` and `zip -r x.zip -- -y hsub` follow links: HardDeny;
     - `zip -ry`, `zip -r --symlinks` and `diff -r --no-dereference` don't.
   - `zip -R` is Unread. `TreeLinkFollow::UnlessFlags` is gone.
3. **Covered by D-230.** `-T`, `--files-from`, `-I`, `--checkpoint-action`, `-@`, `--files0-from`, `--add-file=` and `--from-file=` are on no list: Ask in every setting.
4. **Known writers.** `sort -o`, `tree -o`/`--output`, `tar -c`/`-r`/`-u`/`-A` and `git … --output` are known writers in `dev` (`words::is_known_writer` uses the shared reader). So `sort -o /dev/sda`, `tar -cf /dev/sda a`, `tree -o /dev/sda` and `git diff --output /dev/sda` are disk-wipe, with a literal device or a link to one.
5. **Globbed words and full records.**
   - A globbed word's matches that are short options are read: exactly under the tool's list (`cp -tslin*` matching `-tslink`), else speculatively. The no-match fallback, the word itself, is read too (`cp -tklink*` with a link named `klink*`).
   - `record_attached` now keeps Store hits, process-dependent paths, unlisted name equivalences, walk caps, multiply-linked files and the value's target for the rules (only hard-deny hits at a last-known cwd).
6. **No HardDeny lost.**
   - Every exact value runs first: `key=value`, listed options' values, and glob `=` splits.
   - Speculative peeling runs after, on its own budget and filesystem caps:
     - the budget is at most 1/16 of the defaults, carved from what is left (at most 1/8);
     - the caps are 1,024 entries, 64 directory opens, 1,024 stats, 128 link reads and 256 canonicalizations.
   - If that budget runs out, the word becomes `Unread(UnresolvablePath)`. Hits already found stand.
   - P2 and `dev` skip any peeled suffix longer than `PATH_MAX` (4,096 bytes): no tool can open it (`ENAMETOOLONG`). A 10 KB cluster therefore no longer starves `dev`. On 883f5da as well as fee6e6d, `echo -<a×10000>; sudo id` was `Ask(Exhausted)`; now it is HardDeny.
   - **Not done:** the cwd canonicalization is not cached. The separate budget and caps, plus the `PATH_MAX` skip, bound the cost.
   - **Deviation:** the review's exact 65-cluster `dd`/`cat`/`cp` lines are "too large to check" (Deny), not HardDeny. On 883f5da too, `dev` reads 63 suffixes of each cluster, which exceeds its `MAX_USES`. The rows pin Deny. Single 10 KB-cluster variants pin HardDeny. The review's "HardDeny on 883f5da" did not reproduce for either line in this harness.
7. **`force_push`** skips the value of every global option in `GIT_GLOBAL_OPTIONS` that takes one, `--attr-source` included.
8. **`mv_destination_operand`** accepts every abbreviation of `--target-directory` (`--t=`, `--target=`, `--target DIR`).
9. **Globbed `--output`.** P2 splits a flag word's glob matches at `=` too. git's `--output`, and every abbreviation of it from `--out` on, is written to: `git diff --output*` matching `--output=out` (out linked to `~/.ssh/authorized_keys`) is credential-read, and atrium-self for the unit file.
10. **Nit.** `trees.rs` no longer uses the raw D-156 match: it reads D-230's options. The lossy text of a reason's flag is charged first, at 3× its length.

### Ordinary commands that ask because of D-230

The coordinator's list keeps fee6e6d's verdicts in Home, under a prefix rule on the tool, and in FullAccess. `d230_ordinary_commands_of_listed_tools` pins them, and passes on fee6e6d and on HEAD alike. The list covers:

- `cp -r`, `cp -a`, `cp -v`, `cp -p`;
- `tar -czf`, `tar -cvf`, `tar -tf`, `tar -xzf`;
- `git diff --stat`, `--name-only`, `--cached`, `HEAD~1`, `-U5 HEAD~1`;
- `git push origin main`, `git push -u origin main`;
- `du -sh .`, `du -s -h src`, `wc -l f`, `wc -c f`, `sort -u f`, `sort -n -k2 f`;
- `rsync -av src/ dst/`, `diff -u a b`, `diff -ru src dst`, `zip -r`, `unzip -l`;
- `ln -s`, `mv -v`, `install -m 644`, `patch -p1 -i`, `tree -L 2`.

What now asks (non-rememberable Ask; D-230 by design): any option not on its tool's list. For example:

- `wc --files0-from=list.txt` and `du --files0-from=…`: an Allow before, in Home and under rules;
- `rsync -e ssh`, `tar -T`, `git diff --ext-diff`, `git push --exec=…`, `cp --foo`, `git --foo status`.

### Existing expectations changed

- **`tests/m1_gate_bypasses.rs` (outside my owned paths, test expectations only):**
  - `r1_f5_value_store_hits_and_doubts_are_kept` (D-230): the `wc`/`du --files0-from` rows now want `AskUnread`. The Store-hit rows moved to `du --exclude-from=sub/./pglink`, with the old verdicts.
  - `r1_f5_plain_values_stay_clear` (D-230): `wc --files0-from=list.txt` now wants `AskUnread`. `du --exclude-from=list.txt` is the Allow row.
  - `r7_f1_f2_f3…` (finding 2): the first unit `diff <(echo a) .` became `diff <(echo a) new.txt`. `diff` now reads `.` as a tree, and `key_link` is in it, so that unit was itself a credential-read hit, which took precedence over the `dd` tail's disk-wipe.
- **`tests/m1_gate_r2_tools.rs`:**
  - `tar -cfdevlin* a` wants any HardDeny. `dev` reads the cluster's last suffix, `*`, as a path written to, and in that world it matches `ulink` (atrium-self wins over disk-wipe). This was already so on fee6e6d.
  - `tar -cfdevli[n]k a` pins disk-wipe.
  - The `secret` deny row uses `secret` and `secret/**`: a `/**` path glob does not match the folder itself, so even `cp -t SECRET a` is Allow under `secret/**` alone. That is rules behavior, not changed here.

### Verification (round 2)

All in my own target dir, `/home/rodrigo/.t59`. No `cargo clean` was run anywhere.

- `cargo test -p atrium-core --no-fail-fast`: 837 passed, 0 failed, 27 ignored (26 test binaries).
- `cargo fmt --all -- --check`: clean.
- `cargo clippy -p atrium-core --all-targets -- -D warnings`: clean.
- Budget tests `r4_f1_f2`, `r9_f4`, `r10_f3`, `r11_f5`: 4 passed, in debug (full suite) and in `--release`.
- The fee6e6d and 883f5da comparisons used extracted copies in the scratchpad, with target dir `/home/rodrigo/.t59b`.

### For the driver

The contract (`docs/contracts/m1-policy-rev4-tools.md`, §5/§6) does not describe D-230's lists. `render_markdown` is unchanged, so `tool_table_markdown_matches_doc` passes. A contract section is needed if the lists should be normative text.

## Round 3

Two parts: the `r10_f3` budget failure on the verify merge, and Neon's round 2 review (`reviews/M1-59-gate-r2-policy-tools-round2.md`) under D-231.

### (a) `r10_f3`: the cost, not the budget

- **Reproduced.** The verify merge `bb04255` (dev + 1b29324), extracted to the scratchpad, fails `r10_f3` with a 28-character target dir (`/home/rodrigo/.t59-pad-nnnnn`; `/home/rodrigo/atrium/target` is 27). The three 120-copy rows are `Ask(Exhausted)`. The binding limit is the allocation budget, not the units.
- **What ate it.** Measured with a temporary trace of the remaining budget before P2's `key=value` pass, before `dev`, and after `dev` (removed before committing), against fee6e6d at the same path length:
  - `options::read_words_of` (P2, every unit), `trees::apply_modeled` (P3) and `dev`'s `writes_by_options` (called by `is_known_writer` and `is_writer` for every unit not in `WRITERS`: `sh`, `sudo`, …) all folded the tool name and allocated an argv vector **before** checking whether the tool has a list at all.
  - The speculative queue's entries were 72 bytes each: two `usize` and an optional glob spelling of three slices.
- **Fix.** `options::lists_of` matches the command word's base name against the lists without allocating (ASCII-case-insensitively, D-231), and every reader calls it first: a tool without a list costs one charged comparison per listed name. The speculative queue entries are now 12 bytes (`u32` unit, argv index, spelling index), and the rare glob spellings sit in their own vector.
- **Result** on the 120-copy row, allocation left after `dev`:
  - 1b29324: 0 (Exhausted);
  - fee6e6d: 20,866 bytes;
  - now: 18,722 bytes. The remaining 2 KB is the speculative pass's queue and the rule target round 2 keeps for an attached value (round 1, finding 5).
- **Proof.** This tree merged with dev 4200dd2 (`git merge-tree`, extracted to the scratchpad, target `/home/rodrigo/.t59-pad-mmmmm`, 28 characters):
  - `r4_f1_f2`, `r9_f4`, `r10_f3`, `r11_f5`: 4 passed;
  - the whole atrium-core suite: 848 passed.

  The budget is unchanged.

### (b) D-231 and the review's findings

Each finding has a test in `tests/m1_gate_r2_tools.rs` (`r3_1` … `r3_11`). All of them fail on 1b29324 and pass now.

1. **tar `-W`/`-H`:** off the list. They read as unlisted options, so the words after them are read.
2. **zip:** Info-ZIP's two-letter options (`-lf`, `-tt`, `-db`, `-sf`, `-nw`, `-DF`, `-jj`, …) win over clusters, so no letter that starts one is listed, and `-lf` is now an unlisted option (doubt: links below the root are followed). `-x`/`-i` (`-x@<list>`) are off. `zip` is a writer for `disk-wipe` only (`zip /dev/sda a`, `zip -lf /dev/sda out.zip a`), so its operands stay reads for the other checks.
3. **`force_push`** reads through `options::read_strings` with `GIT_GLOBAL_OPTIONS` and `GIT_PUSH_OPTIONS`, as P3 does, and its own parser is deleted.
   - `--m` is read as `--mirror`. `--push`, `-qo` and `--recurse-submodules` take their values.
   - For an unlisted word, the old fallbacks stay: a short cluster containing `f`, and a prefix of a forcing, implicit or `--repo` option.
   - `--exec` and `--receive-pack` may take the next word, so a refspec is checked in both readings.
   - `-c` and `--config-env` keep their arity (see `UnreadValue` below).
4. **git `-U`** is `Optional` (attached number only).
5. **`exact_value`** reads a `~` right after the word's first `=` as `literal_kv` does (`value_home_tilde`: the raw text, `eq_tilde`). `word_cwd` falls back to the start for such a value, as for an absolute one.
6. **`dev`'s long suffixes:** a suffix longer than `PATH_MAX` is still not read as a path. For `sed`/`awk` scripts, `push_long_suffix_tokens` gives the exact tokens that reading each skipped suffix gave on fee6e6d, in one charged pass over the word.
   - The review's `w …/authorized_keys` row asks on fee6e6d as well, short or long, so it is pinned as a non-rememberable Ask.
   - The `r`, `w atriumd.service` and `awk getline` rows are HardDeny again.
7. **`tar --delete`** is in tar's `creates`, so `-f /dev/sda` is `disk-wipe`.
   - Not taken: the review's second part, letters after an unlisted letter of a dash cluster (`tar -Gcf /dev/sda`). Those letters may be the unlisted option's value, so reading them as options would make a HardDeny from an over-approximation (§1). Such a cluster stays Unread (Ask), as on 883f5da.
8. **patch `-e`/`--ed`, `-g`/`--get`, `--follow-symlinks`:** off. **tree `-l`, `-R`, `-H`:** off. **tree `-o`/`--output`:** listed with the new `OptArg::UnreadValue(Write)`: the unit is `Unread(UnsupportedFlagEffect)`, and its file is still a write, so `tree -o /dev/sda` stays `disk-wipe`.
9. **Program names** match ASCII-case-insensitively: `lists_of`, `lookup_modeled_options`, git's `diff`/`push` subcommands, P2's `is_git` and `force_push`.
10. **install `-S`:** off (only `--suffix`). `cp`, `mv` and `ln` also keep only `--suffix`.
11. **The speculative step** sits behind the `path_role || Flag` guard, so a `grep -e` pattern is not peeled (D-210).

**Further D-231 changes:**

- **Whole long names.** Every list of a tool with more than one implementation takes long names whole (`long_prefixes: false`): which option an abbreviation names depends on the implementation's own list (`bsdtar --mod` is `--modification-time`, GNU's is `--mode`). git's lists keep abbreviations (one implementation).
- **`OptArg::UnreadValue(kind)`.** It is a value-taking option whose effect is not followed: Unread, with only its arity used. It is used for git's `-c` and `--config-env`, and for tree's `-o`/`--output`. `--exec-path` is `Unread`.
- **The single readers.** `dev`'s `is_writer` reads `sort`/`tree` through `options::may_write_by_options`, which replaces its own `-o`/`--output` match. `is_known_writer` uses the same reader.

Each list's doc comment names what was left out and why. The whole audit, tool by tool (GNU / BSD-macOS / busybox / Info-ZIP):

- **tar:** kept the letters the three read alike: `c r t u x z j J Z a v k m p P O U w B f C b X`. It also keeps the long names they share, plus `--delete`. Dropped:
  - `-h`/`-L`/`--dereference`: follow links;
  - `-H`, `-W`, `-n`, `-l`, `-o`, `-q`, `-I`, `-s`: their meaning differs between implementations;
  - `-A`, `-d`, `-i`, `-N`, `-V`;
  - `--newer`/`--mtime`: may name a file;
  - the GNU-only exotica.
- **zip:** `r R(Unread) q y X 0–9`, `--junk-paths`.
- **unzip:** `l t v q o n j p d`.
- **diff:** dropped `-l`/`--paginate` (runs `pr`) and short `-v`.
- **du:** dropped `-H -L -D` and `--dereference*`.
- **cp:** dropped `-H -L --dereference --keep-directory-symlink` (follow links), `--copy-contents` (reads devices), `-c` (a GNU context vs a macOS clone) and `-S`.
- **ln:** dropped `-L`/`--logical`, `-F` (meanings differ), `-d` and `-S`.
- **install:** dropped `-s`/`--strip` (runs `strip`), `-S`, `-D`, `-T` (`--no-target-directory` kept).
- **rsync:** dropped `-L -k -K` and `--copy-*`/`--keep-dirlinks`.
- **git diff:** dropped `--textconv` and `--submodule`.
- **git push:** dropped `--signed` (runs the signing program).

### Ordinary commands that start asking because of the shrink

These get a non-rememberable Ask in every setting. Before, they were an Allow under a rule or in FullAccess. `d231_options_left_out_ask` pins a sample of them.

- **tar:**
  - `tar -chzf …` and `tar -cLf …` (follow links): `adversarial_m1_18`'s K2 row changed for this;
  - `tar -H posix …`, `--owner=0`, `--group=0`, `--mode=…`, `--mtime=…`, `--sort=name`, `--transform`, `--wildcards`, `--checkpoint`, `--totals`, `--overwrite`, `--skip-old-files`, `--exclude-caches`, `--null`, `--posix`, `-S`/`--sparse`, `--absolute-names`, `--blocking-factor`, `--cd`, `-A`, `-d`, `-i`, `-n`, `-o`, `-q`, `-V`, `-W`/`--verify`.
- **zip:** `zip -rj`, `-v`, `-u`, `-f`, `-d`, `-g`, `-o`, `-e`, `-D`, `-l`, `-n`, `-P`, `-Z`, `-t`, and `-x`/`-i` patterns (`zip -r out.zip src -x '*.o'`).
- **cp, du, rsync, ln:**
  - `cp -L`/`-H`/`-c`, `cp -S .bak` (use `--suffix`);
  - `du -L`/`-H`/`-D`;
  - `rsync -L`/`-k`/`-K`;
  - `ln -L`/`-F`/`-d`.
- **install, diff, patch, tree:**
  - `install -s`, `install -D`, `install -S`;
  - `diff -l`;
  - `patch -e`, `patch -g N`, `patch --follow-symlinks`;
  - `tree -o out.txt`, `tree -l`, `tree -R`, `tree -H`.
- **git:** `git diff --textconv`, `git diff --submodule`, `git push --signed`. `git -c`, `--config-env` and `--exec-path` were code-runner triggers already, so their verdict is unchanged.
- **Abbreviated long options** of every non-git listed tool (`sort --out=f`, `du --exclude-f=…`).

Unchanged: everything in `d230_ordinary_commands_of_listed_tools` and `ordinary_in_project_commands_keep_their_verdicts`, which pass as before.

### Existing expectations changed

- **`tests/adversarial_m1_18.rs`** (outside my owned paths, test expectation only): K2's ordinary `tar -chzf /tmp/x.tgz clean` now wants `d223` (Ask in every setting), because `-h` follows links (D-231).
- **`src/policy/v4/tools/tests.rs`:**
  - `home_readonly_forbidden_flags_and_only_never_emit_unread`: tree's `-o`, `--output=`, `--out=` and `-aR` are now Unread as well as not Home-eligible. The other rows are unchanged.
  - The D-156 test's `cp -S .old` row became `cp --suffix .old`.

### Verification (round 3)

All in my own target dirs (`/home/rodrigo/.t59-pad-*`, 28 characters each, one per tree). `/home/rodrigo/atrium/target` was not touched, and no `cargo clean` was run.

- Worktree: `cargo test -p atrium-core --no-fail-fast` 848 passed, 0 failed; `cargo fmt` clean; `cargo clippy -p atrium-core --all-targets -- -D warnings` clean.
- Merged with dev 4200dd2: 848 passed, including the 4 budget tests. bb04255 at the same length fails `r10_f3`.
- The new rows fail on 1b29324 (an extracted copy).

## Round 4

This round answers Neon's round 3 review (`docs/agents/reviews/M1-59-gate-r2-policy-tools-round3.md`: 3 blockers, 1 major, 1 nit). D-231 was applied strictly: when in doubt, an entry came off.

### Findings

1. **`tree` clusters.** tree's own parser gives each value letter the next word, even inside a cluster, and reads the letters after it as more options. `ModeledOptions` has a new field, `values_follow`, which is true only for tree.
   - Under it, `options::read_token` never reads an attached value. A cluster with a value letter before its last letter is Unread (`UnsupportedFlagEffect`).
   - `read_words` queues one value per value letter, in order. So `tree -Lo 1 X` reads `1` as text and `X` as a write: `disk-wipe` on `/dev/sda`, and `atrium-self` on `$HOME/…/atriumd.service`, which restores 883f5da's verdict.
   - `-Ll` and `-LRHlo` stop at the unlisted `l`/`R`, so they are Unread. `tree -L 2` and `tree -dL 2` are unchanged.
2. **Off the lists:**
   - `cp --parents`.
   - `-b`, `--backup` and `--suffix` in `cp`, `mv`, `ln` and `install`.
   - In `patch`: `-b`/`--backup`, `--backup-if-mismatch`, `-B`, `-Y`, `-z` and `-V`.
3. **`bsdtar` and `gtar` share `tar`'s row.** `v4::tools::classify_unit` looks them up as `tar` (ASCII-case-insensitively). This gives them `DerivedDestinationWriter` on `-x`/`--extract`/`--get`, the old-style key, the `tar` tree reader and the `tar` list. `-P` is off the list.
4. **`cp -r`:** `-r` is now in `cp`'s `follows` (`TREE_READERS`), and it stays listed. Ordinary `cp -r dir dir2` inside the project keeps its verdict: it already asked through `DerivedDestinations`, and the walk finds no link. A link below the root is now followed, so `cp -r hsub dst` with `hsub/k -> ~/.ssh/id_rsa` is `credential-read`.
5. **`wc --total`** is Required (`lv`).

The audit also added one rule (`options::remote_archive`): GNU tar reads `-f host:file` (a `:` before any `/`) as a remote archive and runs `rsh` for it. A `tar -f` value of that form makes the unit Unread, whether it comes as the next word, attached, or from a key bundle.

### Rows (`tests/m1_gate_r2_tools.rs`)

- Tests `r4_1` … `r4_5` hold one test per finding, and `r4_6_audit_removals_ask` holds the audit's removals.
- Every row in these six tests fails on 6b75338 (in an extracted copy, with its own target dir) and passes now. For `r4_1`, the rows after its first `finish` were checked separately.
- `r4_kept_verdicts` holds the neighbouring rows that pass on both and must not change:
  - `tree -Lo 1 <absolute …atriumd.service>`, which was already `atrium-self` on 6b75338;
  - `tree -dL 2`;
  - `bsdtar`/`gtar -czf`;
  - `wc --total never f`.

### Commands that newly ask, and changed expectations

**Newly asking.** Each of these is now a non-rememberable Ask:
- every command that uses an entry removed in the audit (the list follows the table);
- `tar -cf host:file`;
- `bsdtar -x…`/`gtar -x…`, as `tar -x…` already did;
- `tree -Ll`;
- tree clusters with a value letter before the last.

**Changed expectations:**
- `tests/adversarial_m1_18.rs` K2 (outside my owned paths; test expectation only): `cp -r proj /tmp/x` is now `["Deny"; 3]` (credential-read through `proj`'s link, as `cp -rL`). I added `cp -R proj /tmp/x` with the old `d223` to keep the non-following case pinned.
- `src/policy/v4/tools/tests.rs`:
  - The D-156 `cp --suffix .old` row is now `cp --sparse always`.
  - In `d156_git_trigger_detection_never_consumes_option_values`, `git --attr-source HEAD status` now expects `UnsupportedFlagEffect`.

### Audit of every D-230 list

How to read the table:
- "—" means the implementation has no such tool or no such option, so it rejects the option and runs nothing (D-231).
- Info-ZIP applies only to `zip` and `unzip`, and only Info-ZIP applies to them: macOS ships Info-ZIP, and busybox `unzip` is noted where it exists.
- "Value" gives the `OptValue` when the option takes one.
- Every long name is matched whole (`long_prefixes: false`), except in git's subcommand lists.

**tar / bsdtar / gtar** (GNU tar, bsdtar = macOS `tar`, busybox tar)

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `-c`/`--create` | create | create | create | writes only the `-f` archive (`creates`) |
| `-r`/`--append` | append | append | — | writes only the `-f` archive (`creates`) |
| `-t`/`--list` | list | list | list | reads the archive |
| `-u`/`--update` | update | update | — | writes only the `-f` archive (`creates`) |
| `-x`/`--extract` | extract | extract | extract | `tar`'s row: `Unread(DerivedDestinations)` |
| `--delete` | delete from archive | — | — | rewrites only the `-f` archive (`creates`) |
| `-z`/`--gzip` | gzip | gzip | gzip | fixed compressor of the stream; no program from the line |
| `-j`/`--bzip2` | bzip2 | bzip2 | bzip2 | fixed compressor of the stream; no program from the line |
| `-J`/`--xz` | xz | xz | xz | fixed compressor of the stream; no program from the line |
| `-v`/`--verbose` | verbose | verbose | verbose | output only |
| `-k`/`--keep-old-files` | don't overwrite | don't overwrite | don't overwrite | writes less |
| `--keep-newer-files` | keep newer | keep newer | — | writes less |
| `-m` | don't restore mtime | same | same | metadata of files already written |
| `-p`/`--preserve-permissions` | restore modes | restore modes | same | metadata of files already written |
| `--same-owner` | restore owner | restore owner | — | metadata of files already written |
| `--no-same-owner` | don't restore owner | same | — | metadata of files already written |
| `--numeric-owner` | numeric ids | numeric ids | — | metadata only |
| `-O`/`--to-stdout` | extract to stdout | same | same | writes no file |
| `--no-recursion` | no recursion | no recursion | — | reads less |
| `--one-file-system` | stay on fs | stay on fs | — | reads less |
| `--exclude-vcs` | skip VCS dirs | skip VCS dirs | — | reads less |
| `--help`, `--version` | print | print | print | output only |
| `-f`/`--file` | archive | archive | archive | Value RwP; GNU's `host:file` is Unread (`remote_archive`) |
| `-C`/`--directory` | change dir | change dir | change dir | Value BaseDir: the unit is Unread |
| `-b` | blocking factor | blocking factor | — | Value Text |
| `-X`/`--exclude-from` | exclude patterns file | same | same | Value RdP (patterns, not a file list) |
| `--exclude` | pattern | pattern | pattern | Value Text |
| `--format` | archive format | archive format | — | Value Text |
| `--strip-components` | strip N | strip N | — | Value Text (extraction is Unread) |

**zip** (Info-ZIP, also macOS; busybox has none). No listed letter starts an Info-ZIP two-letter option.

| Entry | Info-ZIP | Why inert |
|---|---|---|
| `-r`/`--recurse-paths` | recurse | tree reader (`TREE_READERS`) |
| `-q`/`--quiet` | quiet | output only |
| `--junk-paths` | store names only | archive contents only |
| `-y`/`--symlinks` | store links as links | follows less (`UnlessProven`) |
| `-X`/`--no-extra` | drop extra fields | archive contents only |
| `-0` … `-9` (10 entries) | compression level | archive contents only |

**unzip** (Info-ZIP, macOS; busybox unzip). The row is always `Unread(DerivedDestinations)`.

| Entry | Info-ZIP | busybox | Why inert |
|---|---|---|---|
| `-l` | list | list | reads the archive |
| `-t` | test | test | reads the archive |
| `-v` | verbose list | verbose list | reads the archive |
| `-q` | quiet | quiet | output only |
| `-o` | overwrite | overwrite | extraction is Unread anyway |
| `-n` | never overwrite | never overwrite | writes less |
| `-j` | junk paths | junk paths | extraction is Unread anyway |
| `-p` | extract to stdout | extract to stdout | writes no file |
| `-d` | extraction dir | extraction dir | Value Dest |

**diff** (GNU, BSD/macOS, busybox)

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `-a`/`--text` | text | text | text | output only |
| `-b`/`--ignore-space-change` | ignore | ignore | ignore | output only |
| `-B`/`--ignore-blank-lines` | ignore | ignore | ignore | output only |
| `-c` | context output | context output | — | output only |
| `-d`/`--minimal` | minimal | minimal | minimal | output only |
| `-e`/`--ed` | print an ed script | same | — | prints; runs nothing |
| `-E`/`--ignore-tab-expansion` | ignore | ignore | — | output only |
| `-i`/`--ignore-case` | ignore | ignore | ignore | output only |
| `-n`/`--rcs` | RCS output | RCS output | — | output only |
| `-N`/`--new-file` | absent = empty | same | same | reads the named trees only |
| `-p`/`--show-c-function` | show function | same | — | output only |
| `-q`/`--brief` | brief | brief | brief | output only |
| `-r`/`--recursive` | recurse | recurse | recurse | tree reader (`Always`) |
| `-s`/`--report-identical-files` | report | report | report | output only |
| `-t`/`--expand-tabs` | expand | expand | expand | output only |
| `-T`/`--initial-tab` | tab | tab | tab | output only |
| `-u` | unified | unified | unified | output only |
| `-w`/`--ignore-all-space` | ignore | ignore | ignore | output only |
| `-y`/`--side-by-side` | side by side | side by side | — | output only |
| `--normal` | normal output | same | — | output only |
| `--left-column` | with `-y` | same | — | output only |
| `--suppress-common-lines` | with `-y` | same | — | output only |
| `--suppress-blank-empty` | output form | — | — | output only |
| `--no-dereference` | don't follow links | same | — | follows less (`UnlessProven`) |
| `--unidirectional-new-file` | absent = empty | same | — | reads the named trees only |
| `--ignore-file-name-case` | ignore | ignore | — | output only |
| `--no-ignore-file-name-case` | don't ignore | same | — | output only |
| `--strip-trailing-cr` | strip CR | strip CR | — | output only |
| `--speed-large-files` | heuristic | heuristic | — | output only |
| `--help`, `--version` | print | print | — | output only |
| `--context[=N]` | context lines | context lines | — | optional Value Text; never takes a word |
| `--unified[=N]` | unified lines | unified lines | — | optional Value Text; never takes a word |
| `-C` | context N | context N | — | Value Text |
| `-U` | unified N | unified N | unified N | Value Text |
| `-D`/`--ifdef` | macro name | macro name | — | Value Text |
| `-F`/`--show-function-line` | regex | regex | — | Value Text |
| `-I`/`--ignore-matching-lines` | regex | regex | — | Value Text |
| `-L`/`--label` | label | label | label | Value Text |
| `-S`/`--starting-file` | name to start at | same | same | Value Text (a name compared, not opened) |
| `-W`/`--width` | width | width | — | Value Text |
| `-x`/`--exclude` | pattern | pattern | — | Value Text |
| `-X`/`--exclude-from` | patterns file | patterns file | — | Value RdP |
| `--tabsize` | N | N | — | Value Text |
| `--horizon-lines` | N | N | — | Value Text |

**du** (GNU, BSD/macOS, busybox)

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `-a`/`--all` | all files | all files | all files | output only |
| `--apparent-size` | apparent | — | — | output only |
| `-b`/`--bytes` | bytes | — | bytes | output only |
| `-c`/`--total` | total | total | total | output only |
| `-h`/`--human-readable` | human | human | human | output only |
| `--si` | powers of 1000 | same | — | output only |
| `--inodes` | count inodes | — | — | output only |
| `-k` | KiB | KiB | KiB | output only |
| `-m` | MiB | MiB | MiB | output only |
| `-l`/`--count-links` | count hard links | same | same | output only |
| `-P`/`--no-dereference` | don't follow | don't follow | — | follows less |
| `-0`/`--null` | NUL lines | — | — | output only |
| `-s`/`--summarize` | summary | summary | summary | output only |
| `-x`/`--one-file-system` | stay on fs | stay on fs | stay on fs | reads less |
| `-g` | — | GiB | — | output only |
| `--help`, `--version` | print | — | — | output only |
| `-d`/`--max-depth` | depth | depth | depth | Value Text |
| `-t`/`--threshold` | size | size | — | Value Text |
| `--exclude` | pattern | — | — | Value Text |
| `-X`/`--exclude-from` | patterns file | — | — | Value RdP |

**wc** (GNU, BSD/macOS, busybox)

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `-c`/`--bytes` | bytes | bytes | bytes | output only |
| `-m`/`--chars` | chars | chars | chars | output only |
| `-l`/`--lines` | lines | lines | lines | output only |
| `-L`/`--max-line-length` | longest line | longest line | longest line | output only |
| `-w`/`--words` | words | words | words | output only |
| `--help`, `--version` | print | — | — | output only |
| `--total` | WHEN (required) | — | — | Value Text |

**cp** (GNU, BSD/macOS, busybox)

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `-a`/`--archive` | `-dR --preserve=all` | `-RpP` | same as GNU | tree reader; follows no link below the root |
| `--attributes-only` | copy attributes only | — | — | writes the named destination only |
| `-d` | `-P --preserve=links` | — | same | follows less |
| `-f`/`--force` | force | force | force | same paths |
| `-i`/`--interactive` | prompt | prompt | prompt | writes less |
| `-l`/`--link` | hard-link instead | same | same | same paths |
| `-n`/`--no-clobber` | don't overwrite | same | same | writes less |
| `-P`/`--no-dereference` | don't follow | don't follow | don't follow | follows less |
| `-p` | preserve mode, owner, times | same (+ flags, ACLs) | same | metadata only |
| `-R`/`--recursive` | recurse, `-P` | recurse, `-P` | recurse | tree reader; follows no link below the root |
| `-r` | = `-R` | recurse following every link | = `-R` | tree reader, in `follows` (finding 4) |
| `--remove-destination` | unlink dest first | — | — | follows less (doesn't write through a link) |
| `--strip-trailing-slashes` | strip `/` | — | — | follows less |
| `-s`/`--symbolic-link` | symlink instead | symlink instead (FreeBSD) | same | same paths |
| `-T`/`--no-target-directory` | dest is a file | — | same | names fewer paths |
| `-u` | update | — | update | writes less |
| `-v`/`--verbose` | verbose | verbose | verbose | output only |
| `-x`/`--one-file-system` | stay on fs | stay on fs | stay on fs | reads less |
| `--debug`, `--help`, `--version` | print | — | — | output only |
| `--preserve[=L]` | preserve | — | — | metadata only; never takes a word |
| `--reflink[=W]` | clone | — | — | same paths; never takes a word |
| `--update[=U]` | update rule | — | — | writes less; never takes a word |
| `--no-preserve` | list | — | — | Value Text |
| `--sparse` | WHEN | — | — | Value Text |
| `-t`/`--target-directory` | dest dir | — | dest dir | Value Dest |

**mv** (GNU, BSD/macOS, busybox)

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `-f`/`--force` | force | force | force | same paths |
| `-i`/`--interactive` | prompt | prompt | prompt | writes less |
| `-n`/`--no-clobber` | don't overwrite | same | same | writes less |
| `--no-copy` | fail across fs | — | — | writes less |
| `--strip-trailing-slashes` | strip `/` | — | — | follows less |
| `-T`/`--no-target-directory` | dest is a file | — | same | names fewer paths |
| `-u` | update | — | — | writes less |
| `-v`/`--verbose` | verbose | verbose | verbose | output only |
| `--debug`, `--help`, `--version` | print | — | — | output only |
| `--update[=U]` | update rule | — | — | writes less; never takes a word |
| `-t`/`--target-directory` | dest dir | — | dest dir | Value Dest |

**ln** (GNU, BSD/macOS, busybox)

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `-f`/`--force` | replace | replace | replace | same paths |
| `-i`/`--interactive` | prompt | prompt | — | writes less |
| `-n`/`--no-dereference` | don't follow dest link | same | same | follows less |
| `-P`/`--physical` | hard-link the link itself | same | — | follows less |
| `-r`/`--relative` | relative link text | — | — | same paths |
| `-s`/`--symbolic` | symlink | symlink | symlink | same paths |
| `-T`/`--no-target-directory` | dest is a file | — | same | names fewer paths |
| `-v`/`--verbose` | verbose | verbose | verbose | output only |
| `-h` | — | = `-n` | — | follows less |
| `--help`, `--version` | print | — | — | output only |
| `-t`/`--target-directory` | dest dir | — | — | Value Dest |

**install** (GNU, BSD/macOS, busybox)

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `-C`/`--compare` | copy if different | same | — | writes less |
| `-c` | ignored | copy (default) | ignored | same paths |
| `-d`/`--directory` | make dirs | make dirs | make dirs | writes the named paths |
| `-p`/`--preserve-timestamps` | keep mtime | keep mtime | keep mtime | metadata only |
| `--no-target-directory` | dest is a file | — | — | names fewer paths |
| `-v`/`--verbose` | verbose | verbose | — | output only |
| `--debug`, `--help`, `--version` | print | — | — | output only |
| `-g`/`--group` | group | group | group | Value Text |
| `-m`/`--mode` | mode | mode | mode | Value Text |
| `-o`/`--owner` | owner | owner | owner | Value Text |
| `-t`/`--target-directory` | dest dir | — | dest dir | Value Dest |

**sort** (GNU, BSD/macOS, busybox)

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `-b`/`--ignore-leading-blanks` | key option | same | same | output only |
| `-d`/`--dictionary-order` | key option | same | same | output only |
| `-f`/`--ignore-case` | key option | same | same | output only |
| `-g`/`--general-numeric-sort` | key option | same | same | output only |
| `-h`/`--human-numeric-sort` | key option | same | same | output only |
| `-i`/`--ignore-nonprinting` | key option | same | same | output only |
| `-M`/`--month-sort` | key option | same | same | output only |
| `-n`/`--numeric-sort` | key option | same | same | output only |
| `-R`/`--random-sort` | random | random | — | output only |
| `-r`/`--reverse` | reverse | reverse | reverse | output only |
| `-V`/`--version-sort` | version | version | version | output only |
| `-c` | check | check | check | writes nothing |
| `-C` | quiet check | same | same | writes nothing |
| `-m`/`--merge` | merge | merge | merge | output only |
| `-s`/`--stable` | stable | stable | stable | output only |
| `-u`/`--unique` | unique | unique | unique | output only |
| `-z`/`--zero-terminated` | NUL lines | same | same | output only |
| `--debug`, `--help`, `--version` | print | print | — | output only |
| `--check[=C]` | check | check | — | writes nothing; never takes a word |
| `-k`/`--key` | key | key | key | Value Text |
| `-t`/`--field-separator` | separator | separator | separator | Value Text |
| `-o`/`--output` | output file | output file | output file | Value WrP |
| `-S`/`--buffer-size` | size | size | — | Value Text |
| `-T`/`--temporary-directory` | temp dir | temp dir | — | Value WrP |
| `--sort` | kind | kind | — | Value Text |
| `--batch-size` | N | N | — | Value Text |
| `--parallel` | N | N | — | Value Text |
| `--random-source` | file | file | — | Value RdP |

**patch** (GNU, BSD/macOS, busybox). Not a `TOOLS` row: the files that the patch names are written as the unknown-tool rules allow.

| Entry | GNU | BSD/macOS | busybox | Why inert |
|---|---|---|---|---|
| `--no-backup-if-mismatch` | no backups | — | — | writes less |
| `-c`/`--context` | context diff | same | — | input format |
| `--dry-run` | dry run | dry run | dry run | writes nothing |
| `-E`/`--remove-empty-files` | remove empties | same | same | removes only patched files |
| `-f`/`--force` | no questions | same | — | same paths |
| `-l`/`--ignore-whitespace` | loose match | same | — | input matching |
| `-n`/`--normal` | normal diff | same | — | input format |
| `-N`/`--forward` | skip reversed | same | same | writes less |
| `-R`/`--reverse` | reverse | reverse | reverse | same paths |
| `-s`/`--quiet`, `--silent` | quiet | quiet | — | output only |
| `-t`/`--batch` | no questions | same | — | same paths |
| `-T`/`--set-time` | mtime from header | — | — | metadata only |
| `-Z`/`--set-utc` | UTC mtime from header | — | — | metadata only |
| `-u`/`--unified` | unified diff | same | — | input format |
| `--verbose`, `--posix`, `--help` | print/mode | same | — | output only; `--posix` writes no backups |
| `-v`/`--version` | version | version | — | output only |
| `-d`/`--directory` | change dir | change dir | change dir | Value BaseDir: the unit is Unread |
| `-D`/`--ifdef` | macro | macro | — | Value Text |
| `-F`/`--fuzz` | N | N | — | Value Text |
| `-i`/`--input` | patch file | patch file | patch file | Value RdP |
| `-o`/`--output` | output file | output file | — | Value WrP |
| `-p`/`--strip` | N | N | N | Value Text |
| `-r`/`--reject-file` | rejects file | rejects file | — | Value WrP |

**rsync** (rsync, macOS's openrsync). There is no busybox rsync. The row is always `Unread(DerivedDestinations)`.

| Entry | rsync | openrsync | Why inert |
|---|---|---|---|
| `-v`, `-q` | verbose, quiet | same | output only |
| `-c`/`--checksum` | checksum | — | compares only |
| `-a`/`--archive` | `-rlptgoD` | same | links copied as links |
| `-r`/`--recursive` | recurse | recurse | tree reader |
| `-u`/`--update` | skip newer | — | writes less |
| `-l`/`--links` | links as links | same | follows less |
| `--safe-links` | skip unsafe links | — | follows less |
| `-H`/`--hard-links` | keep hard links | — | same paths |
| `-p`/`--perms` | perms | perms | metadata only |
| `-o`/`--owner`, `-g`/`--group` | owner, group | same | metadata only |
| `-D`, `--devices`, `--specials` | device/special files | same | same paths (part of `-a`) |
| `-t`/`--times` | times | times | metadata only |
| `-O`/`--omit-dir-times` | skip dir times | — | metadata only |
| `-n`/`--dry-run` | dry run | dry run | writes nothing |
| `-W`/`--whole-file` | no delta | — | same paths |
| `-x`/`--one-file-system` | stay on fs | same | reads less |
| `--existing`, `--ignore-existing` | skip new/existing | — | writes less |
| `--delete` | delete extraneous in dest | same | inside the destination (Unread anyway) |
| `-m`/`--prune-empty-dirs` | prune | — | writes less |
| `--numeric-ids` | numeric ids | same | metadata only |
| `-I`/`--ignore-times`, `--size-only` | compare mode | `--size-only` | same paths |
| `-z`/`--compress` | compress stream | same | transport only |
| `--stats`, `-h`, `--progress`, `-i` | output | some | output only |
| `--partial`, `-P` | keep partial files | — | in the destination only |
| `-S`/`--sparse` | sparse | — | same paths |
| `--mkpath` | make dest parents | — | in the destination only |
| `--no-perms`/`-owner`/`-group`/`-times`/`-links` | turn off | — | preserves or copies less |
| `--help`, `-V`/`--version` | print | print | output only |
| `--exclude`, `--include` | pattern | pattern | Value Text |
| `--exclude-from`, `--include-from` | patterns file | same | Value RdP |
| `--chmod`, `--max-size`, `--min-size`, `--bwlimit`, `--timeout`, `--compress-level`, `--info`, `--debug`, `--out-format` | settings | some | Value Text |
| `--log-file` | log file (cwd-relative) | — | Value WrP |

**tree** (Steve Baker's tree, the only implementation on Linux and Homebrew; `values_follow`)

| Entry | tree | Why inert |
|---|---|---|
| `-o`/`--output` | output file | UnreadValue WrP: Unread, still a write |
| `-a -d -f -i -x` | all, dirs only, full path, no indent, one fs | listing only |
| `-p -s -h -u -g -D -F` | perms, size, human, user, group, date, type mark | listing only |
| `-q -N -Q` | nonprintables as `?`, as is, quoted | listing only |
| `-C -n -A -S` | colour, no colour, ANSI lines, CP437 lines | listing only |
| `-J` | JSON output | listing only |
| `-v -t -r -c -U` | version, mtime, reverse, ctime sort, unsorted | listing only |
| `--noreport --inodes --device --dirsfirst --prune --matchdirs --ignore-case --du --si` | listing switches | listing only |
| `--help`, `--version` | print | output only |
| `-L`, `-P`, `-I`, `-T` | level, pattern, ignore pattern, title | Value Text, the next word |
| `--charset`, `--filelimit`, `--timefmt`, `--sort` | settings | Value Text |

**git** (one implementation, so the GNU, BSD, busybox and Info-ZIP columns don't apply).

- **Global options:**
  - **Listed:**
    - `-P`/`--no-pager` and `-v`/`--version`: output only.
    - `--no-replace-objects` and `--no-lazy-fetch`: read less.
    - `--literal-`/`--glob-`/`--noglob-`/`--icase-pathspecs`: pathspec matching only.
    - `--no-optional-locks` and `--no-advice`: change no paths.
    - `--html-path`, `--man-path` and `--info-path`: print a path.
    - `--namespace` and `--list-cmds`: Value Text.
  - **Listed for arity, and the unit is Unread:**
    - `-c`, `--config-env` and `--exec-path`: code-runner triggers too.
    - `--attr-source`: it picks which attributes select the drivers.
    - `-C`, `--git-dir`, `--work-tree` and `--super-prefix`: BaseDir.
  - **Off:**
    - `-p`/`--paginate`: runs the pager.
    - `-h`/`--help`: runs `git help`, which may run a man viewer.
    - `--bare`: reads the cwd as a repository.
- **`git diff`:**
  - **Output-format switches** change only what is printed: `-p`/`--patch`, `-u`, `-s`/`--no-patch`, `--raw`, `--patch-with-raw`, `--patch-with-stat`, `--numstat`, `--shortstat`, `--summary`, `--compact-summary`, `--cumulative`, `--name-only`, `--name-status`, `-z`, `--full-index`, `--binary`, `-a`/`--text`, `-W`, `--no-prefix`, `--default-prefix`, `--no-color`, `--no-color-moved`, `--no-stat`, `--combined-all-paths`, `-R`, `-1`/`-2`/`-3`/`-0`.
  - **Comparison switches** also change only what is printed: `--minimal`, `--patience`, `--histogram`, the whitespace ignores, `--no-renames`, `--rename-empty`, `--no-rename-empty`, `-D`, `--find-copies-harder`, `--pickaxe-all`, `--pickaxe-regex`, `--indent-heuristic`/`--no-indent-heuristic`, `--ita-(in)visible-in-index`.
  - **Exit status:** `--exit-code`, `--quiet`, `--check`.
  - **Do less:** `--no-ext-diff` and `--no-textconv` turn drivers off.
  - **What is compared:** `--cached`, `--staged`, `--merge-base`. `--no-index` is modeled by `trees::apply_git`.
  - **Optional values, which never take a word:** `--stat`, `--unified`, `--word-diff`, `--color`, `--color-words`, `--color-moved`, `--relative`, `--abbrev`, `--ignore-submodules`, `--dirstat`, `-M`, `-C`, `-B`, `-X`, `-U`.
  - **Text values:** `-G`, `-S`, `-l`, `-I`, `--diff-algorithm`, `--word-diff-regex`, `--color-moved-ws`, `--src-`/`--dst-`/`--line-prefix`, `--diff-filter`, `--output-indicator-*`, `--inter-hunk-context`, `--stat-*`, `--anchored`, `--rotate-to`, `--skip-to`.
  - **Path values:** `-O` (RdP) and `--output` (WrP).
  - **Off:** `--ext-diff`, `--textconv` and `--submodule`.
- **`git push`:**
  - **Listed:**
    - Ref selection: `--all`, `--branches`, `--mirror`, `--tags`, `--follow-tags`, `--no-follow-tags`, `-d`, `--prune`. They act on the remote, and `force_push` reads them (`implicit`).
    - Forcing: `-f`, `--force-with-lease[=]`, `--force-if-includes` and their `--no-` forms. `force_push` reads these too.
    - Transport and output: `--atomic`/`--no-atomic`, `-n`, `--porcelain`, `-u`, `--thin`/`--no-thin`, `-q`, `-v`, `--progress`/`--no-progress`, `-4`, `-6`.
    - `--verify`: the default, which runs the hook as plain `git push` does. `--no-verify` runs less.
    - Turn something off: `--no-signed`, `--no-recurse-submodules`.
    - Value Text: `--repo` and `-o`/`--push-option`.
  - **Listed for arity, and the unit is Unread:** `--recurse-submodules`, which pushes the submodules too.
  - **Off:** `--receive-pack`, `--exec` and `--signed`.

**Removed in the audit.** Unless noted, any use of these now asks.
- **tar:**
  - Removed: `-P`, `-U`/`--unlink-first`, `-w`/`--interactive`, `-B`, `-Z`/`--compress`, `-a`/`--auto-compress`, `--zstd`, `--lzma`, `--same-permissions`, `--no-same-permissions`, `--xattrs`, `--no-xattrs`, `--acls`, `--no-acls`.
  - The `-f host:file` rule is also new.
- **zip:** `-R` (it was Unread already).
- **diff:** `-Z`/`--ignore-trailing-space`, `--color`, `--palette`, and the eight `--*-format` options.
- **du:** `-S`, `-B`/`--block-size`, `--time`, `--time-style`.
- **cp:** `--parents`, `-b`, `--backup`, `--suffix`, `-Z`, `--context`.
- **mv:** `-b`, `--backup`, `--suffix`, `--exchange`, `-Z`, `--context`.
- **ln:** `-b`, `--backup`, `--suffix`.
- **install:** `-b`, `--backup`, `--suffix`, `-Z`, `--context`, `--preserve-context`.
- **patch:** `-b`/`--backup`, `--backup-if-mismatch`, `-B`, `-Y`, `-z`, `-V`, `--merge`, `--binary`, `--quoting-style`, `--reject-format`, `--read-only`.
- **rsync:**
  - Removed: `-R`/`--relative`, `-b`/`--backup`, `--suffix`, `--backup-dir`, `--inplace`, `--append`, `-T`/`--temp-dir`, `--partial-dir`, `--link-dest`, `--compare-dest`, `--copy-dest`, `-E`, `-A`, `-X`, and the five `--delete-*` variants.
  - rsync was Unread already, so its verdicts are unchanged.
- **git:** `-p`/`--paginate`, `-h`/`--help` and `--bare` were removed. `--attr-source` and push's `--recurse-submodules` are now Unread for arity; this keeps `force_push`'s HardDenies (`r2_7`, `r3_3`).

**Not addressed, for the driver:**
- GNU patch writes `.orig` backups when a patch does not match, and `SIMPLE_BACKUP_SUFFIX` and `VERSION_CONTROL` change that name.
- Info-ZIP reads options from the `ZIPOPT` and `UNZIP` environment variables.

These come from the environment, not from the line, so they are outside the option lists.

### Verification (round 4)

All runs used my own target dirs (`/home/rodrigo/.t59-pad-*`, 28 characters each, one per tree). `/home/rodrigo/atrium/target` was not touched, and no `cargo clean` was run.

- Worktree: `cargo test -p atrium-core --no-fail-fast` gave 855 passed, 0 failed. This includes the 4 budget tests in `m1_gate_bypasses` (`r4_f1_f2`, `r9_f4`, `r10_f3`, `r11_f5`). `cargo fmt` and `cargo clippy -p atrium-core --all-targets -- -D warnings` are clean.
- 6b75338, in an extracted copy with its own target dir: every row of `r4_1` … `r4_6` fails, and `r4_kept_verdicts` passes.
- Rebased onto dev 8221a9b, which has M1-60 merged. Git applied all four commits without a conflict, and M1-60's `evaluate.rs` changes and mine are both in place. After the rebase, `cargo test -p atrium-core --no-fail-fast` gave 884 passed, 0 failed, including the 4 budget tests. fmt and clippy are clean.

## Round 5

This round answers Neon's round 4 review (`docs/agents/reviews/M1-59-gate-r2-policy-tools-round4.md`), which had 1 minor finding.

**The fix.** git.c reads `--list-cmds` only as `--list-cmds=<group>`: a bare `--list-cmds` is "unknown option", and git runs nothing. It is now `lo` (Optional), so it never takes the next word. `git --list-cmds push origin +main` therefore reads `push` as the subcommand again, and 883f5da's `force-push-protected` is back.

**The other global options with a value,** checked against git 2.56.1 in a temp dir with a fake HOME:
- `--exec-path[=path]` never takes the next word. It is already listed as Unread with no value.
- `--config-env`, `--attr-source`, `--namespace`, `--git-dir` and `--work-tree` take either `=` or the next word, so they stay Required.
- `-c` and `-C` take the next word.
- `--super-prefix` is gone from git 2.56, which rejects it. It stays BaseDir: the unit is Unread.

**The row.** `r5_1_git_list_cmds_takes_no_next_word` has 3 lines in 4 settings. All 12 cases fail on e270ae0 (in an extracted copy with its own target dir) and pass now.

**Verification.** `cargo test -p atrium-core --no-fail-fast` gave 885 passed, 0 failed, including the 4 budget tests. fmt and clippy are clean. All runs used my own target dirs, which are 28 characters long. dev's code has not moved since 8221a9b, so no rebase was needed.
