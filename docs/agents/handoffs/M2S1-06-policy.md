# M2S1-06-policy handoff

Branch `agent/opus/M2S1-06-policy`, written by the orchestrator (Claude Opus 5.5). It needs the contract change of [PedroI1S/atrium#21](https://github.com/PedroI1S/atrium/issues/21) (D-P003, D-P005, D-P007, and S1's definitions made precise), which merges first.

## Where each requirement is

1. **S1 and its Test.**
   - Code: `policy/v4/evaluate/workspace.rs` (new: which S1 row a Clear part is in, containment, git metadata), and `decide_clear` and the recursive-root rule in `policy/v4/evaluate.rs`. A call is a workspace call only when `PolicyInput.folder` is set; without it, every verdict is rev 4's.
   - Tests: `tests/m2s1_policy.rs`, on real folders (a main worktree in home, a linked worktree outside it, links out of the folder and into it):
     - `s1_table_rows_by_preset_and_path_kind`: every row in every preset, with and without a covering rule: contained, outside, the sibling folder with the same beginning, symlinked out, a link outside that points in, moves across both ways and with one path, the folder itself, `.git`, nested `.git`, `.GIT`, a git folder with another name and a folder holding it, recursive searches (home, a folder holding it, roots that do or may hold a store), commands, Fetch, MCP, Store hits, Unread parts and hard denies. Also: a folder the daemon would refuse contains nothing, and a thread with no folder keeps rev 4.
     - `s1_covering_rules_keep_rev4_authority`: Store hits, Unread (program) (D-224), unscoped Any (D-223), one rule per unit, and Deny rules.
     - `s1_directory_change_floor_holds`: eight ways to change directory, with no rule, an Any rule and prefix rules, in every preset: a fixed ask.
   - Unit test: `evaluate::workspace::tests::s1_rows_are_the_contracts`, with the evaluator's own tests in `v4/evaluate/tests.rs`.
2. **rev 4's and D-218's suites.** Changed only where D-P003 moves a FullAccess row, each citing it, and where `resolve` took a `RuleScope`. Where a suite compared Home with FullAccess, it now goes through `full_access_column` in `tests/common_adversarial/mod.rs`, which allows FullAccess only where the Home verdict is an Unread ask, and never for a fixed floor (a directory change, a multiply-linked file, a whole-tree read of home). The generated tool table's text in `policy/tools.rs` follows the contract's `m1-policy-rev4-tools.md`.
   - **What still asks under FullAccess** (review round 2): a whole-tree read of home, an ancestor of home or `~/.config` (D-P007: `UnreadReason::WholeTreeOfHome`, kept an Ask in `decide_clear`), and a command line whose words use up the speculative pass's budget or filesystem caps (Exhausted, in `resolve_kv_hard_deny_aliases`). Tests: the three `m2s1_06_*` tests in `tests/m1_gate_r2_tools.rs`. That pass's budget doubled, so an ordinary compiler line still fits.
   - **Filesystem caps** (review round 3): `FsCaps` in `policy/model.rs` keeps one set for the paths a call names, one for its globs and one for its tree walks (`FsWork`), and the best-effort pass has a fresh one. When the call's own words use a set up (`FsCaps::padded`), `decide_recorded` records the call as Exhausted, so it asks under FullAccess too; a walk, or one glob over a big folder, stays Unread. Tests: `m2s1_06_padding_a_line_with_paths_never_allows`, `m2s1_06_a_big_tree_does_not_hide_a_key_named_after_it` and `m2s1_06_a_glob_over_a_big_folder_is_not_padding` in `tests/m1_gate_r2_tools.rs`.
   - **Filesystem caps** (review round 4): finding the protected roots on disk (`RootAliases::roots`, `FsWork::Aliases`) and S8's check of a recursive root (`check_s8_protected_root`, `FsWork::Protected`) have caps of their own. A big `~/.ssh` or one big folder that S8 reads is Unread, never Exhausted; recursive roots repeated until S8's caps run out are Exhausted. Every spelling of one root shares the check made before the first (`FsCaps::during_root`, review round 5). Test: `m2s1_06_big_folders_on_disk_are_not_padding`, which also repeats a root.
   - **git's own options before `grep`** (review rounds 3 and 4) no longer count as the folder searched (`git_grep` in `policy/v4/tools/trees.rs`). Only a separate `-C dir` does, since git reads there; the values of `--git-dir`, `--work-tree` and `--super-prefix` are checked as paths, and the cwd is still checked. An attached `-Cdir` can't be read apart from its flag: the call is Unread (a base-dir change) and the cwd is checked, not that folder, so under FullAccess it runs, as any line Atrium can't read in full does (D-P003). Tests: `m2s1_06_git_options_before_grep_do_not_hide_the_cwd` and `m2s1_06_git_folder_options_before_grep_do_not_hide_the_cwd` in `tests/m1_gate_r3_tools.rs`.
   - **A word that looks like `--output`** (`apply_git`'s scan, review round 5) is a file written, but a word git reads otherwise (a pattern, an option's value) becomes a flag's path value, not a tree, so the cwd is still checked; a path keeps its role, the subcommand word its own. Test: `m2s1_06_an_output_lookalike_does_not_hide_the_cwd`.
   - **A word Atrium couldn't place** (review round 6): a recursive reader with an option Atrium doesn't know, or a flag after an operand, may read the cwd whatever it seemed to name, so the cwd is checked too (`ToolEffects::cwd_read_too`, set in `classify_search` and `git_grep`; `grep '^' -r`, `git grep --no-index -f /dev/null -e '^'`). In `git_grep` an option its table leaves out is checked as a path, never a tree, and no operand after one is taken for the pattern. Tests: `m2s1_06_an_unplaced_word_does_not_hide_the_cwd` and `m2s1_06_git_unknown_options_keep_their_paths_checked` in `tests/m1_gate_r3_tools.rs`.
   - **A search's cwd is checked too** (Pedro's decision [D-P010](../decisions/D-P010-search-checks-its-cwd.md), after round 6): `rg`, `grep -r` and `git grep` that name a tree still have the cwd checked for hard denies, with no walk (`ToolEffects::searches_cwd`; `check_root_holds_protected` in `paths/recursive.rs` stops `check_tree_root_impl` after S8). A cwd that is a protected path or holds one is HardDeny in every setting, whatever tree is named; nothing else about the cwd counts, so Home's read-only rule and D-P007 are unchanged. At an unknown cwd the check doesn't run (the unit is Unread already). The `vault` tests in `tests/adversarial_ordinary.rs` now run their searches from a folder beside `vault` (from `vault`, which holds a link into `~/.ssh`, they are HardDeny, and they check that too). Test: `dp010_a_search_naming_a_tree_still_checks_its_cwd` in `tests/m1_gate_r3_tools.rs`.
   - **A pattern file** (`rg -f`, `grep -f`, review round 4) is checked as a path but names no tree, so the cwd is still the tree read (`is_recursive_root_role` in `paths/command.rs`, `compute_command_home_readonly` in `evaluate.rs`, and attached forms in `v4/tools.rs`). This was so on `dev` too. Test: `m2s1_06_a_pattern_file_does_not_hide_the_cwd`.
3. **§3.4's workspace rules.**
   - Precedence and matching: `policy/v4/rules.rs` (a Workspace rule has Home's rank and matches only its own workspace; a Home rule matches only a Home thread), tests in `v4/rules/tests.rs` and `s1_workspace_rule_scope_precedence`, which also remembers an approval for the workspace through the ledger and sees it hold in another thread of that workspace and nowhere else.
   - Pairing: `remembered_scope` in the daemon's `commands.rs`, unit test `a_remembered_scope_fits_where_the_thread_runs`, socket test `a_home_thread_cannot_remember_for_a_workspace` in `tests/requests_fake.rs` (the refused answer leaves the request open and no rule behind).
   - Creating a Workspace rule: `create_rule` in `commands.rs`, test `create_rule_takes_a_workspace_rule_only_for_a_workspace_that_exists` in `tests/create_rule.rs` (the store is seeded, since creating workspaces is M2S1-07a's).
4. **The Security page's note:** `app/src/ui/Security.tsx`, test in `app/src/ui/security.test.ts`.

## Two tests that failed on CI

Neither failure came from the policy. Both are fixed here:
- **`random_hostile_lines_never_panic_and_nothing_sensitive_is_allowed`** (Linux) has a 60 s bound and took 63 s. The same test took 40 to 53 s on other runs that day, and locally the policy change makes no difference (23 s before and after). The bound is now 240 s.
- **`a_killed_daemon_is_recovered_at_the_next_start`** (macOS) was refused its second start by a lock its own first daemon had just dropped. A process another test is starting holds a copy of every open file from its `fork` to its `exec`, the lock included (measured: with four threads starting processes, most locks dropped and taken again were refused, for up to 2 ms). `Rig::boot` now waits for it, up to 5 s. The refusal of a second daemon is still tested, by `a_second_daemon_in_the_same_home_is_refused`.

## Not done

- No real thread runs with a folder yet: wiring `sessions.rs` (cwd, `folder`, `git_dirs`, `workspace_id`) is M2S1-07a's requirement 4.

## Verification

Run on macOS 27 with `CARGO_TARGET_DIR=~/.t`, as CI runs them:
- `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`, `scripts/check-protocol-ts`: clean.
- `pnpm --dir app typecheck` and `pnpm --dir app test`: 384 passed, 48 todo.
- `cargo test --locked --workspace --no-fail-fast`: 1624 passed, 0 failed, 190 ignored (none of them M2S1-06's).

## Gotchas

- Containment compares bytes exactly and git metadata compares names folded; both fail closed (a wrong case asks).
- A recursive search of a root that holds a store is a Store hit, as in rev 4, so it asks in Trusted too; a root that only holds the home folder, or could hold another credential, is "any other Clear part".
- An Any rule names no program, so it still covers no Unread part (D-223), in a workspace too.
