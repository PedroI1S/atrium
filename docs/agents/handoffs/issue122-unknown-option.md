# issue122-unknown-option handoff (after rework round 1)

Verdicts are written as four letters: Home, Home with a prefix rule on the tool, Home with an Any rule, Full Access. `D` = credential hard deny, `!` = another hard deny (Atrium's own data, disk wipe), `A` = Allow, `U` = Ask because the call is Unread, `X` = Ask because a budget ran out. "Before" is `dev` as merged in `5bb616f1`.

## For Pedro: ordinary lines that newly ask under Full Access (D-013)
There are two kinds. In both, the same search **without** the unknown option already asks on `dev`.

**1. A filter that selects a big tree, after an unknown option.** It ran before because the filter was thrown away. Measured with n `.rs` files in the project, 100 to a folder:

| Line | `dev` | Branch |
|---|---|---|
| `rg -g '*.rs' foo .` and `grep -r --include='*.rs' foo .` (no unknown option) | asks from 1,050 files | the same |
| `rg --zz -g '*.rs' foo .`, also without the `.`, also with `-g '!x'` | never asks (up to 9,000) | **asks from 1,350 files** |
| `grep -r --zz --include='*.rs' foo .` | never asks | **asks from 1,350 files** |
| `rg --zz -g '*.rs' -g '*.toml' foo .` | never asks | **asks from 1,300 files** |
| `rg -g '*.rs' --zz foo .` (filter first) | asks from 525 files | the same |

Still no ask at 9,000 files: `rg --zz foo .`, `rg --zz foo big .`, `rg --zz -g '*.toml' foo .`, `rg --zz -g '!x' foo .`, `rg --zz -g '*.rs' foo src`, `rg --zz foo *`, `grep --zz -rn foo .`, `git grep --zz foo`.

The files were counted in steps of 50 (25 for the last row).

**2. `git --zz x grep foo` in the home folder** (`UUUA` → `UUUU`). It may be a `git grep` of the whole home, which asks under Full Access. `git grep --zz foo` there is `UUUU` on `dev` too. In a project it still runs. The same goes for `git --zz log grep foo` and other lines with a word `grep` after an unknown option of `git` itself.

## Newly denied ordinary lines
Each has an unknown option, or (`grep` family) an option after an operand. The project holds a link `sub/klink` to a key.

| Kind | Example | Before → after | Without the option |
|---|---|---|---|
| A filter after the option that selects a protected file | `rg --zz -g '*' foo ~`, `grep -rn foo . --include='k*'` | UUUA → DDDD | DDDD |
| Several filters: each is checked alone (point 3 of the brief) | `rg --zz -g '**/*.js' -g '*link' foo .` | UUUA → DDDD | **UUUA** |
| A case option in doubt: the filter is read both ways | `rg --zz --glob-case-insensitive -g '[!K]link' foo .`; `rg --glob-case-insensitive --zz --no-glob-case-insensitive -g KLINK foo .` | UUUA → DDDD | **AAAA** |
| `foo` may be the option's value, `src` the pattern, and then the project is searched | `rg --zz foo -g klink src` | UUUA → DDDD | **AAAA** |
| `foo` may be the option's value and the `**` word the pattern (D-P011) | `rg --zz foo sub/**/*`, `rg --zz foo -- sub/**/*`, `git grep --zz -n foo sub/**/*`, `git grep --zz=x foo sub/**/*` | UUUA → DDDA | **UUUA** |
| `git --zz x grep …` that reads a protected file | `git --zz x grep --no-index sub/**/klink empty` | UUUA → DDDA | DDDA |
| After a `cd` that is now followed past an unknown option of `git`, `sed` or `find` | `cd proj && git log --zz-unknown; cat sub/klink` | UUUU → DDDD | DDDD |
| The same after a `sed` script Atrium can't clear, **with no unknown option** | `cd proj && sed 'w out' README.md; cat sub/klink` | UUUU → DDDD | (no option) |

**Not newly denied any more** (they were in round 0): `rg --zz=x foo sub/**/*`, `rg --zz -n foo sub/**/*`, `rg --zz -e pat sub/**/*`, `rg src -e pat --zz -g klink`, `grep -r src -e pat --zz --include=klink`, and finding 7's lines (`cd proj & …`, `if false; …`, backticks, `echo "$X"; …`).

## The findings
"Test" names are in `tests/issue122_unknown_option.rs` unless they start with `p2_tests` or `tools::tests`.

| # | Done | Test |
|---|---|---|
| 1 | Fixed. The protected names are matched on every tree with no folder needed on disk. A relative word that isn't there is kept when a protected name lies under it. | `a_protected_folder_that_is_not_there_yet` |
| 2 | Fixed as decided: names on all trees first, then the walks; running out is `Exhausted`. | `a_big_tree_asks_as_without_the_option` (the renamed test), `a_big_tree_hides_no_link` |
| 3 | Fixed. After an unknown option of `git` itself, every later word that may be the subcommand is looked at; if one is `grep`, the unit is a `git grep` too. | `a_word_between_git_and_grep`, `a_git_grep_of_the_whole_home` |
| 4 | Fixed in `evaluate.rs` (below). | `a_second_command_after_the_cd`, `after_a_cd` |
| 5 | Fixed: a `git grep` in doubt may name no tree, so the folder is walked. | `a_hard_link_and_a_long_git_grep` |
| 6 | Fixed: the old accounting is back. | `p2_tests::issue122_d_p011_has_less_after_a_costly_unit` |
| 7 | Fixed by the same change as 4; `hits_past_git_grep` is gone. | `a_cd_that_may_not_run` |
| 8 | Fixed: each (id, source) is kept once, and D-P011's words have `SEARCH_UNITS`. The test covers the first; nothing tests the second. | `p2_tests::issue122_the_second_reading_repeats_nothing` |
| 9 | Fixed: no second walk where the call's own did it, and one extra budget in all (below). The test covers the walk. | the same |
| 10 | Fixed: a set of 32 readings keeps the operands apart from "an option gave the pattern". | `an_ordinary_search_keeps_its_verdict`, `tools::tests::a_search_is_read_in_doubt_only_with_an_unknown_option` |
| 11 | This text is corrected, except for the two points below. | |

**Rejected, measured:**
- **Finding 11.1, `cp`.** `cp --zz-unknown .npmrc ~` and `cp --zz-unknown klink sub` are `DDDD` on `dev` and on the branch. `install` and `ln` do have the gap.
- **Finding 11.3, `rg --zz foo -- sub/**/*`.** It is rightly denied (`DDDA`): `--zz` may take `foo`, and then the first word after `--` is the pattern. The other three lines of that point were wrong denies and are fixed.

**Found while testing:** a line with some hundred `-e w` words spent the folder opens that all walks of a call share, so `rg --zz` + 500 × `-e w` + `-L .` asked (`X`) though the plain line is denied. Fixed (`walk_ran_short`), test `a_long_line_loses_nothing`.

## What changed
- **`v4/evaluate.rs`**: an option the runner hook doesn't know (`git`, `sed`, `find`) no longer stops a `cd` from being followed (`cd_stops`). Any other Unread part of P1 still does, and so does running out. The call stays Unread as before.
- **Both looks are kept.** A line `dev` denied because a word was looked up in the start folder must stay denied. So after such a `cd`, each word is looked up in the new folder and, for hard denies only, in the folder before the first `cd`. For `key=value` words this is a second call of `resolve_kv_hard_deny_aliases` (`second_looks`). Test: `where_the_line_started`.
- **`sed`**: its table gives one reason both for an unknown option and for a script it can't clear, so both stop counting. Either way `sed` is a child and can't move the shell.
- **`v4/tools.rs`, `tools/options.rs`, `tools/trees.rs`**: `Readings`, `git_grep_in_doubt`, and which words D-P011 must check.
- **`v4/paths/command.rs`, `searches_in_doubt`**: runs once per call, after the call's own checks, in four stages: (1) protected names against the filters on every tree, (2) D-P011's words, (3) paths, only those the call's own pass didn't cover, (4) the filters' walks, plain names before patterns. It only adds hard denies, and `Exhausted` when a stage runs out.
- **`v4/paths/recursive.rs`**: `names_over_probes`, `filter_name_hits`, `walk_filters_alone`.

**Only moved, for the reviewer:** in `recursive.rs`, the body of `check_filter_on_root_inner` is now `walk_selected` and `match_probes`, with `probe_matcher` and `match_hard_deny_probes` cut out of it. In `command.rs`, `SearchWords` holds the old `search_*` fields, and `first_name_exists` and `subject_targets` were cut out of other functions. The rest of the diff there is new behaviour.

## Budgets: one extra, and the sentence of §8 that would change
The searches in doubt have **one** extra budget as large as the call's, in fixed shares: 1/4 names, 1/8 words, 1/4 paths, the rest filters. So the worst case is 2 budgets (it was 4, or 8). Each stage also has fresh filesystem caps.

The sentence (`docs/contracts/m1-policy-rev4.md`, §8): "**One compute budget per check,** shared by lexing, unwrapping, expansion, matching and the best-effort pass." I didn't touch it. It would need "…; a search with an option Atrium can't read has one more, of the same size, for its other readings".

I also built both ways of staying inside the one budget:

| | One extra budget (branch) | 1/4 set aside, only that | 1/4 set aside, plus what the call's pass leaves |
|---|---|---|---|
| `rg --zz -g '*.rs' foo .` asks from | 1,350 files | 300 or fewer | 1,100 |
| `rg --zz -g '*.rs' -g '*.toml' foo .` asks from | 1,300 | 300 or fewer | 1,050 |
| `rg -g '*.rs' --zz foo .` asks from (`dev`: 525) | 525 | see below | see below |
| `rg --zz` + 2,000 × `-e w` with `-L .`, `-g klink .` or `-g 'k?ink' .` (plain: denied) | denied | not measured | **asks: the hard deny is lost** |

For the third row I took 1/4 from the call's own pass, which both ways have to do, and left the rest as on the branch: it then asks from 400 files.

So one budget makes more ordinary lines ask, and in the last column loses hard denies. That is why I kept the extra one.

## Cost
- A line with no search that has an Unread reason pays only a look at its effects.
- Any search with an Unread reason is read once more (128 units per word plus its length), also when the reason isn't an unknown option (`rg -t rust foo .`, `grep -r --exclude='*.log' foo .`). It then stops.
- A line with a `cd` followed past an unknown option looks its words up in two folders.

Debug build, Full Access, 9,000 files, busy machine:

| Line | `dev` | Branch |
|---|---|---|
| `rg foo .` | 27 ms (noisy) | 10 ms |
| `rg --zz foo .` | 43 ms (noisy) | 15 ms; round 0 walked twice |
| `rg --zz -g '*.rs' foo .` | 52 ms | 97 ms |
| `rg --zz` + 1,000 × `-e w` | 105 ms | 120 to 205 ms |
| `rg --zz` + 2,000 × `-e w` | 150 ms | 210 to 257 ms |

## Point 8: the same gap in other tools, for a new issue
Measured with `sub/klink` and `.npmrc` in place, the same on `dev` and on the branch. Not touched here:

| Line | Verdict | Without the option |
|---|---|---|
| `install --zz-unknown .npmrc ~` | UUUA | DDDD |
| `install --zz-unknown klink sub` | UUUA | DDDD |
| `ln --zz-unknown .npmrc ~` | UUUA | DDDD |
| `ln --zz-unknown -s ../../.ssh/id_rsa sub/x` | UUUA | DDDD |
| `git --zz-unknown x diff --no-index ~/.local/share empty` | UUUA | !!!! |

By reading, the first four come from `derived_names`, which gives up at an unknown option. `cp` is not affected on these lines.

**Now right through `evaluate.rs`:** the lines after a `cd` with `sed`, `find`, `git diff`, `log`, `add` and `archive` that were a gap in round 0 (`a_second_command_after_the_cd`).

## Tests and the change that makes each fail
`tests/issue122_unknown_option.rs` has 19 tests on the real gate, Full Access asked directly. With `dev`'s `src`, 17 fail. The two that pass guard what must not change: `a_cd_that_may_not_run` and `where_the_line_started`.

I made each change below on the final `src`, one at a time, and saw these fail:

| Change | Fails |
|---|---|
| `cd_stops = p1_unread` | `a_second_command_after_the_cd`, `after_a_cd`, `a_word_between_git_and_grep` |
| `cd_stops`: any unknown option is enough to follow the `cd` | `a_cd_that_may_not_run` |
| No `second_looks` | `where_the_line_started` |
| `cd_in_doubt` always false | `where_the_line_started` |
| `sed`'s reason not counted | `a_second_command_after_the_cd` |
| No `git_grep_in_doubt` | `a_word_between_git_and_grep`, `a_git_grep_of_the_whole_home` |
| `git grep`: `may_name_no_tree: false` | `a_hard_link_and_a_long_git_grep` |
| `git grep`: no D-P011 words | 5 tests, among them `the_lines_of_the_issue` |
| No `filter_names` before the walks | `a_protected_folder_that_is_not_there_yet`, `a_big_tree_asks_as_without_the_option` |
| `may_name`: only what is on disk | `a_protected_folder_that_is_not_there_yet` |
| Missing words not skipped | `a_long_line_loses_nothing` and 2 more |
| A stage that runs out says nothing | `a_big_tree_asks_as_without_the_option` |
| Patterns walked before names | `a_big_tree_asks_as_without_the_option` |
| No filter walks | 8 tests |
| No words stage | 7 tests |
| No paths stage | `letters_after_an_unknown_one`, `a_big_tree_hides_no_link`, `a_long_line_loses_nothing`, `a_hard_link_and_a_long_git_grep` |
| `reads_more` ignored | `letters_after_an_unknown_one`, `a_big_tree_hides_no_link` |
| Every path looked at twice | `p2_tests::issue122_the_second_reading_repeats_nothing` |
| Every hit kept | the same |
| No `walk_ran_short` | `a_long_line_loses_nothing` |
| Finding 6's accounting | `p2_tests::issue122_d_p011_has_less_after_a_costly_unit` |
| `names_no_tree`: a later pattern changes nothing | `an_ordinary_search_keeps_its_verdict`, `a_search_is_read_in_doubt_only_with_an_unknown_option` |
| D-P011 checks every word | `an_ordinary_search_keeps_its_verdict` |
| Sure filters dropped in the paths stage | `a_sure_filter_narrows_the_doubt` |
| `case_in_doubt` always false | `a_filter_after_it_only_adds` |
| A late `grep` option is no doubt | `an_option_after_an_operand` |

**A wider comparison with `dev`** (scratch, not in the branch): 27,900 lines × 4 settings. They pair 19 first commands (`git`, `sed`, `find`, `rg`, …, with and without an unknown option) with 45 second ones, joined by `;`, `&&` and `|`, and with `;` in the other order, after 8 forms of `cd`; plus 180 `git … grep` lines in 3 folders. No verdict got weaker. The only new asks under Full Access are `git --zz x grep` and its like in the home folder. The product code has not changed since.

Another 272 lines ran a search of a big tree after the followed `cd`, before or after a deny in the start folder: none lost.

## To verify
```
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo test --locked -j 3 -p atrium-core --test issue122_unknown_option
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo test --locked -j 3 -p atrium-core --lib policy::v4
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo test --locked -j 3 -p atrium-core
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo clippy --locked -j 3 -p atrium-core --all-targets -- -D warnings
cargo fmt --all --check
```
I ran the first (19 pass, about 6 s), the unit tests of `policy::v4::paths` (134), `::tools` (19) and `::evaluate` (64), clippy and fmt: all clean.

## Not checked, and doubts
- **Not run:** the full suite, any other integration test, anything on Linux, a release build, the branch merged with today's `dev` (#120, #123).
- The file counts above come from the budget's units, not from time, so they don't depend on the machine's speed. They do change with the length of the paths.
- `a_big_tree_asks_as_without_the_option` needs 3,000 files to run the budget out. If the budget grows, it needs a bigger tree.
- When the call's own pass runs out in one command, the commands after it aren't visited, and so not read in doubt either. The call asks (`X`), as on `dev`.
- `rg --zz` + 500 or more `-e w` with a harmless `src` asks (`X`) on `dev` and on the branch, though the plain line is allowed. Not changed.
