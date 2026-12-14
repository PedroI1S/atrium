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
3. **§3.4's workspace rules.**
   - Precedence and matching: `policy/v4/rules.rs` (a Workspace rule has Home's rank and matches only its own workspace; a Home rule matches only a Home thread), tests in `v4/rules/tests.rs` and `s1_workspace_rule_scope_precedence`, which also remembers an approval for the workspace through the ledger and sees it hold in another thread of that workspace and nowhere else.
   - Pairing: `remembered_scope` in the daemon's `commands.rs`, unit test `a_remembered_scope_fits_where_the_thread_runs`, socket test `a_home_thread_cannot_remember_for_a_workspace` in `tests/requests_fake.rs` (the refused answer leaves the request open and no rule behind).
   - Creating a Workspace rule: `create_rule` in `commands.rs`, test `create_rule_takes_a_workspace_rule_only_for_a_workspace_that_exists` in `tests/create_rule.rs` (the store is seeded, since creating workspaces is M2S1-07a's).
4. **The Security page's note:** `app/src/ui/Security.tsx`, test in `app/src/ui/security.test.ts`.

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
