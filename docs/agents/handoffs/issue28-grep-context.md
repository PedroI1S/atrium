# issue28-grep-context handoff

Branch `agent/opus/issue28-grep-context`, issue 28. No contract change.

**The issue is only partly done.** `dev`'s best-effort pass now finds a recursive search after a bare `--context` in either build's reading (point 4). The main table is unchanged: a bare `--context` still takes the next word, as GNU does (point 3 waits for the new issue below).

The writer ran `cargo fmt`, `cargo check --tests` and real macOS `grep` on harmless files. **No test has run.** Every verdict below comes from reading the code.

## What changed
- `v4/evaluate/dev/deny.rs`: `--context` left `GREP_VAL_L`, and `grep_recursive` reads it itself. After a bare one, every later word that looks like an option is read as one: no word is skipped as a value, and `--` doesn't end the options. `--context=NUM` changes nothing after it.
- `tests/m1_gate_r3_tools.rs`: three tests, `i28_*`.
- The brief: narrowed to this, with the reason.

**It only adds hits.** Up to the first bare `--context` nothing differs. After it, today's code skips some words and may stop at `--`; the new code reads all of them. So every word read as an option today still is, and each one that made the line recursive (or unknown, which counts as recursive) still does. The answer is used only to add hits (`UnitFacts::walks`; its other use, `lister`, is for `ls`).

One limit: a line that newly counts as recursive costs one more comparison per path, so a line already at the end of its budget could run out sooner.

## How each spelling is read
The same for `grep`, `egrep`, `fgrep`, `zgrep` and `ggrep`. `rgrep` shares the main table and is always recursive in `dev`'s pass.

| Spelling | macOS `grep` (tried) | Main table, before and after | `dev`'s pass, before | After |
|---|---|---|---|---|
| `-C NUM`, `-CNUM` | takes a value | value | value | value |
| `--context=NUM` | value attached | flag, takes no next word | the same | the same |
| `--context` | takes no next word | takes the next word (GNU) | takes the next word | both readings |
| `--con`, `--cont`, `--conte`, `--contex`, with or without `=NUM` | as `--context` | unknown | unknown, counts as recursive | the same |

- `egrep`, `fgrep` and `zgrep` were tried on macOS with `--context`, `--context=1` and `--cont`: they read them as `grep` does. `--co` is ambiguous and refused.
- **Atrium is stricter than `grep` on shortened spellings, on purpose.** Reading `--contex=3` as `--context=3` would turn an Ask into Allow in Home and with an Any rule.
- `--context=3` has the same verdicts as on `dev`: the main table is untouched, and `dev`'s pass reads it as before.

## Verdicts that change
No line newly asks, in any preset. In particular `grep --context 3 foo src` is still Allow in Home, with an Any rule and under Full Access.

Some lines go from Allow to **hard deny in every preset, Full Access included**. They need a bare `--context`, a later word that looks like a recursive or unknown option, and a path that a recursive search may not reach: a folder linked from `~/.ssh` or one that holds it, or a glob that matches a folder holding credentials.
- `grep -e x --context -r .` in such a folder, and `grep -e x --context -r vault`. macOS searches them recursively.
- `grep --context -e -- -r vault`, the same.
- **False block:** `grep --context 3 -e -r vault`, where `-r` is the pattern in both builds. Accepted, to keep the reading simple and one pass over the line.

**Still open under Full Access on macOS** (as on `dev`): `grep -e '^' --context sub/klink` reads the key behind the link and is Allow. Outside Full Access D-P011 blocks it.

## Tests, and the change that must make each fail
1. `i28_a_bare_context_hides_no_recursive_search`
   - Put `"context"` back in `GREP_VAL_L` and remove the `name == "context"` branch: `--context -r .`, `--context -r vault` (all tools but `rgrep`) and `--context -e -- -r vault` become Allow.
   - `dd = true` instead of `dd = !either`: the `-e --` line and the `eval` with `--` fail.
   - Drop `&& !either` in the short options: the `eval` with `-A` fails. In the long ones: the `eval` with `--regexp`.
   - `return None` for a bare `--context`: `grep --context 3 -e x vault` becomes a hard deny. `either = true` also for `--context=`: `--context=3 -- -r vault` becomes a hard deny.
   - Remove `C` from `GREP_VAL_S`: `-C -r vault` becomes a hard deny.
   - The `--contex` and `--cont` lines guard `dev`'s behaviour: they fail if `grep_recursive` accepts shortened names.
2. `i28_words_after_context_keep_their_hard_denies` passes on `dev` too; it guards against point 3 done alone. Remove `context` from `GREP_FLAGS` (keeping `-C`): the three `--include` lines become Allow under Full Access and Ask elsewhere, and the `-dsub/klink` and `sub/**/klink` lines become Ask. The `--context=2 sub/klink` and `-R` lines are controls. `-C sub/klink` fails if `-C` stops being checked by D-P011.
3. `i28_context_spellings_keep_their_verdicts` passes on `dev` too. Make `flag_long` accept unique prefixes: the `--contex` and `--cont` lines become Allow. Read `--context` as unknown: `grep --context 3 foo README.md` asks in Home and with an Any rule.

## To verify
```
env CARGO_TARGET_DIR=/Users/pedro/.t-28 cargo test --locked -p atrium-core --test m1_gate_r3_tools i28_
env CARGO_TARGET_DIR=/Users/pedro/.t-28 cargo test --locked -p atrium-core
env CARGO_TARGET_DIR=/Users/pedro/.t-28 cargo clippy --locked -p atrium-core --all-targets -- -D warnings
```
The second one also checks that the generated contract file still matches the table.

## For a new issue
**An option Atrium doesn't know makes a search lose two checks.** This is on `dev` today, for `rg` and the `grep` family. The verdicts are what the code should give; please measure them with the real gate.

The world: `~/.npmrc` and `~/.ssh/id_rsa` exist, `~/proj/sub/klink` links to that key, and `~/proj/empty` is an empty folder. All lines run from `~/proj`.

**1. Filters are dropped.** `v4/tools.rs`, `classify_search`: `raw_filters.retain(…)` removes every filter after the unknown option, and with `unknown_before` the two-word form (`--include X`) is never recorded. So `check_filter_on_root` (`v4/paths/recursive.rs`) doesn't look for what the filter selects.

| Line | Home, prefix or Any rule | Full Access |
|---|---|---|
| `grep -r --include=.npmrc token ~` | hard deny | hard deny |
| `grep -r --exclude-from x --include=.npmrc token ~` | Ask | **Allow** |
| `grep -r -e '^' --include=klink .` | hard deny | hard deny |
| `grep -r -e '^' --exclude-from x --include=klink .` | Ask | **Allow** |

**2. D-P011's word check is skipped.** `v4/paths/command.rs`, the `if !is_path_role(role)` branch that calls `check_search_word`: after an unknown option `classify_search` gives every word the role `Path`, so the branch is not taken. The path check doesn't read the tails of a short cluster, nor count a `**` match that only some shells make.

| Line | Home, prefix or Any rule | Full Access |
|---|---|---|
| `grep -dsub/klink '^' empty` | hard deny | Allow (D-P011) |
| `grep --exclude-from x -dsub/klink '^' empty` | **Ask** | Allow |
| `grep -e '^' --label sub/**/klink empty` | hard deny | Allow (D-P011) |
| `grep --exclude-from x -e '^' --label sub/**/klink empty` | **Ask** | Allow |

**Choice A: keep both checks after an unknown option.** `classify_search` also records the filters it reads there, and `command.rs` also runs D-P011's check on the words that were turned into paths. It should only add hard denies. What needs care:
- A kept filter must not narrow the check without it. `check_tree_root_steps` passes `!filters.is_empty()` to `walk_followed_links` and `walk_hard_links`, and more than one filter is only Unread. So a filter after an unknown option has to be an extra check beside the unfiltered one.
- Such a filter may really be the unknown option's value (`--exclude-from --include=x`), so it may add hits and never remove one.
- Under Full Access the first kind of line goes from Allow to hard deny. The second kind changes only outside it.
- `git grep` has a reader of its own (`v4/tools/trees.rs`), which I didn't check for the same gap.

**Point 3 of this task waits for that.** After it:
- `flag_long_budgeted` and its call in `classify_search` must know whether a value is attached. The reader cuts `=NUM` off before it looks the option up, so the table alone can't tell `--context` from `--context=3`.
- `grep --context 3 foo src` would then ask in Home and with an Any rule, where it is Allow today; under Full Access it would still run. That is worth showing Pedro first.

## Unsure of
- GNU `grep`, `ggrep` and `rgrep` aren't on this Mac. Their reading of `--context NUM` is from the issue, not tried.
- `Want::Allow` in Home for `grep --context 3 -e x vault` and its neighbours: the older test of `grep -e -r vault` only says "not denied" there.
