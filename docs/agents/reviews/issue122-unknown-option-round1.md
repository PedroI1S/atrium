# issue122-unknown-option review, round 1 (Neon)

## Verdict
**request changes**

## Findings

### 1. Lost hard deny (`DDDD` → `UUUA`, Allow under Full Access) for a filter on a non-existent protected root
- **Where:** [recursive.rs:397-402](../../../crates/atrium-core/src/policy/v4/paths/recursive.rs#L397-L402) (`check_filters_alone`), [command.rs:632-641](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L632-L641) (`doubt_roots`).
- **Concrete case:** When `~/.aws` (or `~/.docker`, `~/.kube`, `~/.config/gh`, `~/.claude`, `~/.codex`) does not exist on disk yet (as in `World::new()`):
  - Without an unknown option, `rg -g 'credentia?s' foo ~/.aws`, `rg -g credentials foo ~/.aws`, and `grep -r --include=credentials foo ~/.aws` are **`DDDD`** (`check_filter_on_root`'s step 1 skips `NotFound`, then step 2 hits the hard-deny probe `<home>/.aws/credentials`).
  - With an unknown option — `rg --zz -g 'credentia?s' foo ~/.aws`, `rg --zz -g credentials foo ~/.aws`, `grep -r --exclude-from x --include=credentials foo ~/.aws` — the verdict drops to **`UUUA`** (Allow under Full Access). `check_filters_alone` returns `Ok(())` on `Err(ResolveError::NotFound)` from `resolver.stat(canonical)` before calling `check_filter_on_root`, so hard-deny probe matching never runs.
  - For a relative root from `~` (`rg --zz -g credentials foo .aws` at `cwd = ~`), `doubt_roots` also drops `.aws` at `first_name_exists` (`NotFound`) before `check_filters_alone` is even reached. (On a long line where `resolve_as_read` exhausts before `.aws/credentials`, `doubt_roots` skips non-existent relative paths for the same reason.)
- **Fix:** In `check_filters_alone`, do not return early on `ResolveError::NotFound` — run probe matching (or call `check_filter_on_root`, whose walk stops immediately on `NotFound` and still runs step 2's probes; running only step 2 on `NotFound` avoids the extra `read_dir`). In `doubt_roots`, do not skip a relative word on `first_name_exists == false` when joining it to `from.0` can be equal to or an ancestor of a protected path or probe under `protected`.

### 2. Silent budget exhaustion in `doubt_filter_hits` weakens `XXXX` (or `DDDD`) to `UUUA` and lets a short command read credentials under Full Access
- **Where:** [command.rs:549-559](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L549-L559) (`check_search_in_doubt`), [command.rs:762-776](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L762-L776) (`doubt_filter_hits`), [recursive.rs:416-435](../../../crates/atrium-core/src/policy/v4/paths/recursive.rs#L416-L435) (`check_filters_alone`), [issue122_unknown_option.rs:356-357](../../../crates/atrium-core/tests/issue122_unknown_option.rs#L356-L357).
- **Concrete case:** In the ordinary 3,000-file project of `a_big_tree_is_no_new_ask` (`big/` has 3,000 `.rs` files; `~` holds `.npmrc`, `.ssh/id_rsa`; `sub/klink -> ~/.ssh/id_rsa`):
  - Without the unknown option, `rg --hidden -g '*' token big ~` (and `grep -r --include='*' token big ~`, and `rg -g '*' token big sub`) is **`XXXX`** — **Ask in every setting, including Full Access** (because `big` exhausts `ComputeBudget` before `~` is walked; with a smaller `big` it is `DDDD`).
  - With a real unknown option, `rg --ignore-file=/dev/null --hidden -g '*' token big ~` (55 bytes), `grep -r --exclude-from=/dev/null --include='*' token big ~`, and `rg --ignore-file=/dev/null -g '*' token big sub` all drop to **`UUUA`** — **Allow under Full Access**. `doubt_filter_hits` walks `big` first, silently exhausts `out.filters.budget`, and never checks `~` or `sub`, letting the real `rg`/`grep` read `~/.npmrc` and `~/.ssh/id_rsa` without asking.
  - Even with two patterns (`rg --ignore-file=/dev/null --hidden -g '*.rs' -g '.npmr?' token big ~`), both go into `doubt.filters[1]`, and `'*.rs'` on `big` exhausts `out.filters.budget` silently before `~` or `'.npmr?'` is ever checked.
  - The same silent exhaustion affects `doubt_path_hits` when a link flag only applies in doubt, e.g. `rg -.L token big sub` (`-.` is ripgrep's real `--hidden` short flag, unlisted in `RG_FLAGS`, so `eff.links.below_root` is `false` and only `doubt_path_hits` walks links).
  - `a_big_tree_is_no_new_ask` itself pins `rg -g '*.rs' foo .` (`XXXX`) weakening to `rg --zz -g '*.rs' foo .` (`UUUA`), violating point 2 of the brief ("No verdict gets weaker, in any preset, for any line").
- **Fix:**
  1. Run hard-deny **probe matching** across all roots before walking any root in `doubt_filter_hits` (cheap, no walk — catches `~` + `-g '*'` / `.npmr?` before `big` can spend the budget).
  2. Do not silently swallow `ComputeBudget`/`AllocationBudget` exhaustion from `doubt_filter_hits` / `doubt_path_hits` (hitting `WALK_MAX_ENTRIES` or `FsCaps` under `FsWork::Walks` already produces `Unread`, not `Exhausted`, so large trees that hit walk caps stay `UUUA`). If keeping `rg --zz -g '*.rs' foo .` at `UUUA` despite `rg -g '*.rs' foo .` being `XXXX` is intentional, it needs a Pedro decision (D-013) and must be flagged at the top of the handoff; otherwise record `Exhausted` when the compute/alloc budget runs out.

### 3. Lost hard deny (`DDDD` → `UUUA`/`UUUU`, `DDDA` → `UUUA`) when `git` has an unknown global option followed by a word before `grep`
- **Where:** [trees.rs:265-336](../../../crates/atrium-core/src/policy/v4/tools/trees.rs#L265-L336) (`apply_git`), [options.rs:514-540](../../../crates/atrium-core/src/policy/v4/tools/options.rs#L514-L540) (`read_unit`).
- **Concrete case:** `options::read_unit` reads `GIT_GLOBAL_OPTIONS` with `stop_at_operand = true`. When an unknown global option is followed by a word before `grep`, `read.git_sub` lands on that word (`"x"`) and `read.git_row` is `None`, so `git_grep` never runs (`reads_recursively = false`, `searches_cwd = false`, `search_words = false`):
  - `git --zz x grep --no-index '^' .` in a folder holding Atrium data (`~/.local/share`) or a hard link to `~/.ssh/id_rsa`: **`DDDD` → `UUUA`** (Allow under Full Access).
  - `git --zz x grep --no-index sub/**/klink empty` in `proj`: **`DDDA` → `UUUA`**.
  - `cd proj && git --zz x grep --no-index '^' sub/klink`: **`DDDD` → `UUUU`** (`hits_past_git_grep` does not run because `effects.search_words` is `false`).
  - `DENIED` in [issue122_unknown_option.rs:208-215](../../../crates/atrium-core/tests/issue122_unknown_option.rs#L208-L215) missed this because it only inserts options after `"git grep --no-index"`, never between `git` and `grep`.
- **Fix:** In `apply_git`, when `read.unknown.is_some()` and `read.git_row` is `None` (or `read.unknown < read.git_sub`), scan the remaining words for a `grep` subcommand (like `classify_git` Case 2) and apply `git_grep` with `cwd_read_too = true`, `reads_recursively = true`, `searches_cwd = true`, `search_words = true`, and every word after `read.unknown` kept as `OperandRole::Path`.

### 4. Lost hard deny (`DDDD` → `UUUU` / `DDDU`) on `cd` + doubtful `git grep` lines whose hit comes from step 3b (`resolve_kv_hard_deny_aliases`) or step 4 (`dev`'s `command_hooks`)
- **Where:** [command.rs:2353-2392](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L2353-L2392) (`hits_past_git_grep`), [evaluate.rs:716-733](../../../crates/atrium-core/src/policy/v4/evaluate.rs#L716-L733) (`CodeRunnerHook`).
- **Concrete case:** Adding an unknown option to `git grep` causes `CodeRunnerHook` to push `UnknownFlag` into P1's sink (`p1_unread = true`), stopping `cd` following in the main `resolve_as_read` pass. `hits_past_git_grep` only re-runs `resolve_as_read` and keeps P2's `HardDenyHit`s; it does not feed `unit_cwds`/`targets` into `resolve_kv_hard_deny_aliases` or `dev`'s `command_hooks`:
  - `cd proj && git grep --no-index --zz '^' README.md; dd if=sub/klink` (and `; cat --file=sub/klink`, `; grep -fsub/klink empty`): **`DDDD` → `UUUU`** (loses hard deny in all four presets).
  - `cd proj && git grep --no-index --zz --output=sub/klink '^' README.md`: **`DDDD` → `DDDU`** (loses hard deny under Full Access — `resolve_kv_hard_deny_aliases` doesn't see `proj`, and `hits_past_git_grep`'s `out.words.check` tags `--output=sub/klink` as `HitSource::SearchWord`, which Full Access skips).
  - `cd proj && git grep --no-index --zz '^' README.md; echo x > sub/devlink` (where `sub/devlink -> /dev/sda`): loses `disk-wipe` hard deny (**HardDeny → `UUUU`**) because `dev` never receives `proj`'s redirect target.
- **Fix:** The clean fix is in `evaluate.rs` (do not push `ConditionalRunner` `UnknownFlag` reasons into P1's `sink` / `p1_unread`, which also closes point 8's `sed`/`find`/`git` `cd` gaps and removes `hits_past_git_grep` completely — requires expanding owned paths or landing with the follow-up). While `hits_past_git_grep` remains in `paths/command.rs`, at minimum resolve `--output=` as `HitSource::Model` in `doubt_path_hits` / `hits_past_git_grep` and document the multi-unit `key=value`/redirect limitation if `evaluate.rs` stays out of scope.

### 5. Lost hard deny (`DDDD` → `XXXX`/`UUUU`) on a long `git grep` searching CWD when the tree holds a hard link to a protected file
- **Where:** [tools.rs:1369-1376](../../../crates/atrium-core/src/policy/v4/tools.rs#L1369-L1376) (`read_search_in_doubt`), [command.rs:730-750](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L730-L750) (`doubt_path_hits`).
- **Concrete case:** Suppose `proj` holds a hard link `sub/hlink` to `~/.ssh/id_rsa`.
  - `git grep --no-index -e w0 -e w1 ... -e w1000` (no tree named, searches CWD): **`DDDD`** via `walk_hard_links` in `check_tree_root_impl`.
  - `git grep --no-index --zz -e w0 -e w1 ... -e w1000`: the 2,000 `-e wK` words become `OperandRole::Path` and exhaust `resolve_as_read` before the implicit CWD check. `read_search_in_doubt` returns `may_name_no_tree: false` for `git grep`, so `doubt_path_hits` calls `check_root_holds_protected` (S8 only, skipping `walk_hard_links`) instead of `check_tree_root_impl`, missing `sub/hlink`.
- **Fix:** Set `may_name_no_tree: true` for `git grep` in `read_search_in_doubt` (`git grep` has empty `filters`, so `doubt_filter_hits` does nothing and `doubt_path_hits` will run `check_tree_root_impl` on CWD).

### 6. Moved `SearchWords::check` changes D-P011's budget accounting and can weaken an `Exhausted` Ask on `dev` to `Allow`
- **Where:** [command.rs:410](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L410) (`SearchWords::check`).
- **Concrete case:** The handoff lists `SearchWords` as a pure move with no behavior change. On `dev`, `check_search_word` updated `ctx.search_left = (units_cap - units_spent, alloc_cap - alloc_spent)`, where `units_cap = ctx.search_left.0.min(ctx.budget.remaining_units() / 8)`. `SearchWords::check` changed this to `self.left = (self.left.0 - spent.0, self.left.1 - spent.1)`.
  - Whenever earlier units in the call spend enough of `ctx.budget` that `ctx.budget.remaining_units() / 8 < self.left.0`, `dev` permanently shrank `search_left` to `remaining / 8 - spent`, whereas the new code leaves `self.left` un-clamped and lets subsequent search words spend up to the original `SEARCH_UNITS`. A search after an expensive earlier unit that exhausted D-P011's budget on `dev` (`XXXX`) can now succeed without exhausting (weakening Ask → Allow).
- **Fix:** Restore `self.left = (units_cap - spent.0, alloc_cap - spent.1);` for the D-P011 path (or keep the clamp in `SearchWords::check` and pass `most` appropriately for `InDoubt.words`).

### 7. `hits_past_git_grep` drops `p1_unread` wholesale, falsely denying lines whose `cd` does not run in the main shell
- **Where:** [command.rs:2353-2392](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L2353-L2392) (`hits_past_git_grep`).
- **Concrete case:** `hits_past_git_grep` unconditionally passes `p1_unread = false` whenever any unit is a doubtful `git grep` and `!p1_parens`, ignoring real P1 Unread constructs that contain no parentheses:
  - `cd proj & git grep --no-index --zz foo; cat sub/klink` (`cd proj &` runs in a background subshell and never changes the main shell's cwd): **`UUUU` → `DDDD`**.
  - `if false; then cd proj; fi; git grep --no-index --zz foo; cat sub/klink` (`cd proj` never runs): **`UUUU` → `DDDD`**.
  - `` echo `cd proj`; git grep --no-index --zz foo; cat sub/klink `` (backtick subshell): **`UUUU` → `DDDD`**.
  - `echo "$X"; cd proj && git grep --no-index --zz foo sub/klink`: **`UUUU` → `DDDD`**.
- **Fix:** Same root fix as Finding 4 (stop counting `ConditionalRunner` `UnknownFlag`s as `p1_unread` in `evaluate.rs`). Also gate `hits_past_git_grep` on `p1_unread` so direct callers with `p1_unread == false` don't run a redundant pass.

### 8. Unbounded `HitSource::SearchWord` records from `InDoubt.words` can exhaust the main budget and turn a Full Access `Allow` into an `Exhausted` Ask
- **Where:** [command.rs:497-513](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L497-L513) (`InDoubt::new`), [command.rs:2613-2618](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L2613-L2618), [evaluate.rs:1066](../../../crates/atrium-core/src/policy/v4/evaluate.rs#L1066), [rules.rs:759](../../../crates/atrium-core/src/policy/v4/rules.rs#L759), [evaluate.rs:285](../../../crates/atrium-core/src/policy/v4/evaluate.rs#L285).
- **Concrete case:** `InDoubt::new` gives `out.words` a full `COMPUTE_BUDGET` (8× D-P011's `SEARCH_UNITS`) and appends every `HardDenyHit(HitSource::SearchWord)` it finds to `out.outcomes`. Downstream `hooks.read_in_full`, `evaluate_rules`, and `decide_recorded` each charge `outcome.parts.len()` against the call's **main** `budget`. Under Full Access, `HitSource::SearchWord` hits are ignored by `decide_clear`, so a large batch of them can push a nearly spent main `budget` into `Exhausted`, turning Allow into Ask.
- **Fix:** Deduplicate `in_doubt` (and `hits_past_git_grep`) hits by `(hard_deny_id, HitSource)` before appending to `out.outcomes` (at most a handful of records, since `decide_clear` only uses the set of `(id, source)` pairs), and cap `InDoubt.words` at `(SEARCH_UNITS, SEARCH_ALLOC)` to match D-P011.

### 9. Budgets: redundant full walks and 3–7 extra full budgets vs §8 ("one compute budget per check")
- **Where:** [command.rs:497-513](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L497-L513) (`InDoubt::new`), [command.rs:1223-1239](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L1223-L1239).
- **Analysis:** The handoff's worst-case bound is right even for a line with many commands (`InDoubt` is per-call on `ExecCtx`, and `hits_past_git_grep` runs once per call, so worst case is 4 budgets, or 8 with a doubtful `git grep` + `cd`). However:
  1. `check_search_in_doubt` runs **before** the unit's normal operand/cwd pass and unconditionally walks every root in `doubt_path_hits`, even when `doubt.recursive == eff.reads_recursively && doubt.links == eff.links` and the normal pass succeeds — so `rg --zz foo .` walks `.` twice (visible in the handoff's 18 ms → 42 ms measurement).
  2. `InDoubt.words` allocates a full budget instead of `SEARCH_UNITS` (1/8).
- **What I would do to stay nearer to one budget without losing a deny or newly asking:**
  1. Run `check_search_in_doubt` **after** the unit's normal pass, and run `doubt_path_hits` only when `doubt` widens `recursive` or `links`, or when the normal pass ran out of budget/caps (eliminating the duplicate walk on ordinary `rg --zz ...` lines).
  2. Replace `InDoubt`'s three full budgets with **one** extra reserve budget (`1× COMPUTE_BUDGET` total, like `HARD_DENY_RESERVE`), partitioned into bounded slices: `1/8` for `words` (matching D-P011), `1/4` for `paths` (when needed), and the rest for `filters` (probes first, then plain names, then patterns). That stays at ≤2 budgets total without touching the main budget (so nothing newly asks) and without letting patterns starve names or `paths` starve `words`.
  3. Move the `git grep` `cd` fix into `evaluate.rs` (Finding 4), eliminating `hits_past_git_grep`'s 4× multiplier entirely.

### 10. `Readings` / `may_name_no_tree` does not promote a prior positional operand when `-e`/`-f`/`--files`/`--type-list` appears later
- **Where:** [tools.rs:1337-1345](../../../crates/atrium-core/src/policy/v4/tools.rs#L1337-L1345) (`after_operand`), [tools.rs:1449-1451](../../../crates/atrium-core/src/policy/v4/tools.rs#L1449-L1451).
- **Concrete case:** In `rg src -e pat --zz -g klink` (or `grep -r src -e pat --include=klink`) run from `proj` (where `src/` has only `main.rs` and `proj/sub/klink -> ~/.ssh/id_rsa`):
  - Without `--zz`, `rg src -e pat -g klink` searches only `src` (`AAAA`), because `classify_search` assigns positional roles after scanning all flags (`has_pattern_flag == true`, so `src` is a path).
  - In `search_in_doubt`, `src` sets `PATTERN` (`{P}`) because `-e` hasn't been seen yet; when `-e` arrives, `live.with(Readings::PATTERN)` leaves `{P}` unchanged instead of promoting `src` to `TREE`. `may_name_no_tree` is then `true`, so `doubt_filter_hits` checks `-g klink` on CWD (`proj`) and denies (`DDDD`) even though every reading names `src` as a tree.
- **Fix:** Track positional operands separately from pattern flags with a 5-bit state (`Readings(u32)`: `POS1`, `POS2`, `PAT_FLAG`, `ENDED`, `VALUE`): a reading names a tree iff `POS2 || (POS1 && PAT_FLAG)`.

### 11. Handoff inaccuracies: Point 8 misses gaps at the project and after `cd`; "Newly denied" and "Cost" omit cases
- **Where:** [docs/agents/handoffs/issue122-unknown-option.md](../../../docs/agents/handoffs/issue122-unknown-option.md#L10-L20), [line 79](../../../docs/agents/handoffs/issue122-unknown-option.md#L79), [lines 100-114](../../../docs/agents/handoffs/issue122-unknown-option.md#L100-L114).
- **Concrete gaps:**
  1. **Point 8 — "At the project, none found" is wrong.** These lose hard denies at the project with no `cd` (**`DDDD` → `UUUA`**, Allow under Full Access):
     - `cp`, `install`, `ln`: `derived_names` ([command.rs:2850-2854](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L2850-L2854)) returns `Ok(())` on `read.unknown.is_some()`:
       - `cp --zz-unknown .npmrc ~` (local `.npmrc` copied into `~`) and `cp --zz-unknown klink sub` (`sub/klink -> ~/.ssh/id_rsa`)
       - `install --zz-unknown .npmrc ~` and `install --zz-unknown klink sub`
       - `ln --zz-unknown -s ../../.ssh/id_rsa sub/x` (from `proj`, relative target resolved against `sub/` is `~/.ssh/id_rsa`, against `proj/` is outside home) and `ln --zz-unknown .npmrc ~`
     - `git` with an unknown global option + word before the subcommand: `git --zz-unknown x diff --no-index ~/.local/share empty` (where `~/.local/share/atrium` exists; `read_unit` takes `x` as the subcommand and skips `diff`'s tree-reader check).
  2. **Point 8 — "After a `cd`" misses `find`:** `find` is the third `ConditionalRunner` in [evaluate.rs:716-733](../../../crates/atrium-core/src/policy/v4/evaluate.rs#L716-L733) alongside `git` and `sed`: `cd proj && find --zz-unknown sub/klink` and `cd proj && find . --zz-unknown; cat sub/klink` lose **`DDDD` → `UUUU`**. (The six `sed`/`git` lines listed in the handoff are all right.)
  3. **"Newly denied" table omits:**
     - Row 4 is broader than stated: [command.rs:574-577](../../../crates/atrium-core/src/policy/v4/paths/command.rs#L574-L577) treats any `-`-prefixed word (including `--zz=x`, known bool flags `-n`/`-i`, `-e pat`, and `--`) as an option that may take the next word, so `rg --zz=x foo sub/**/*`, `rg --zz -n foo sub/**/*`, `rg --zz -e pat sub/**/*`, and `rg --zz foo -- sub/**/*` are also newly denied (`UUUA` → `DDDA`) even when `sub/**/*` cannot be the pattern or a flag's value.
     - A case toggle in doubt: `rg --zz --glob-case-insensitive -g '[!K]link' foo .` and `rg --glob-case-insensitive --zz --no-glob-case-insensitive -g KLINK foo .` (`AAAA` without `--zz`, `UUUA` → `DDDD` with it).
     - A filter checked on CWD when `may_name_no_tree` is true: `rg --zz foo -g klink src` (and `rg src -e pat --zz -g klink` per Finding 10): `AAAA` without `--zz`, `UUUA` → `DDDD` with it.
     - Multi-command lines with a doubtful `git grep` + `cd` + another P1 Unread construct (Finding 7, currently only mentioned under "Not checked, and doubts" at the bottom).
  4. **"Cost" line 79:** Says "Only a search with an unknown or late option pays. Any other line pays a look at its effects." Any search with any `eff.unread` (e.g. `rg -t rust foo .`, `rg -d 2 foo .`, `rg -g '!target' foo .`, `grep -r --exclude='*.log' foo .`) initializes `InDoubt` and scans `argv` in `read_search_in_doubt` before returning `Ok(None)`.

## Already on dev
- `rg -g '*.rs' foo .` on a 3,000-file tree exhausts `ComputeBudget` (`XXXX`, asking under Full Access) before reaching `WALK_MAX_ENTRIES = 4,096` (`Unread`, Allow under Full Access), because `check_filter_on_root` runs full path resolution and `push_target_records` on every matching file.
- `derived_names` (`cp`, `install`, `ln`) returning early on `read.unknown.is_some()`, `git --zz x diff --no-index ...` losing its subcommand to `x`, and `ConditionalRunner` (`git`, `sed`, `find`) `UnknownFlag` reasons setting `p1_unread` in `evaluate.rs` and stopping `cd` following (Point 8 follow-up issue).

## Checked and fine
- **Owned paths:** Only owned paths were modified by the worker commits (`41759b67` added only the brief itself; `5bb616f1` merged `origin/dev`). The diff stat for `paths/command.rs` (+650/−163) matches the handoff.
- **Moved helpers (`first_name_exists`, `subject_targets`, `last_known_checks`, `resolve_as_read`):** Apart from `SearchWords::check` (Finding 6), charges, caps, and behavior match `origin/dev` line by line.
- **Core `Readings` transitions (`split`, `or`, `map`, `with`, `--`, unknown long/short options, clusters with letters after an unknown letter, word that is both a value and an option):** Verified across `rg` and the `grep` family; no reading is lost for filters, recursion, or link following (modulo Finding 10's over-approximation).
- **Wrappers and nested shells:** P1 strips §4 wrappers into `unit.removed_wrappers` and expands modeled `sh`/`bash`/`dash -c` scripts into child units, so `check_search_in_doubt` and `hits_past_git_grep` see them.
- **Tests:** `crates/atrium-core/tests/issue122_unknown_option.rs` asks `SessionGate` directly for Full Access, cleans up via `Tmp`'s `Drop`, spawns no child processes, has no timing/sleep flakiness, and covers the issue table, short clusters, late flags, filters, and long lines across Linux/macOS-safe fixtures. (Note: `a_big_tree_is_no_new_ask` will need updating once Finding 2 is resolved.)
