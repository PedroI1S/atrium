# issue122-unknown-option handoff

Verdicts are written as four letters: Home, Home with a prefix rule on the tool, Home with an Any rule, Full Access. `D` = credential hard deny, `A` = Allow, `U` = Ask because the call is Unread, `X` = Ask because a budget ran out.

## Ordinary lines whose verdict changes
**None newly asks**, in any preset. The change can only add hard denies.

**Newly denied.** Each of these has an unknown option, or (`grep` family) an option after an operand:

| Kind | Example (project holds a link `sub/klink` to a key) | Before → after | Without the unknown option |
|---|---|---|---|
| A filter after the option that selects a protected file, or a link to one, in the searched tree | `rg --zz -g '*' foo ~`, `grep -rn --exclude-from=.gitignore --include='k*' foo .` | UUUA → DDDD | DDDD |
| The same, with several filters: each is checked alone | `rg --zz -g '**/*.js' -g '*link' foo .` | UUUA → DDDD | **UUUA** |
| The same, for a `grep` option after the operands | `grep -rn foo . --include='k*'` | UUUA → DDDD | the same line with the option first is DDDD |
| An unquoted `**` word that matches a protected file, as the search's first word or after an option | `rg --zz foo sub/**/*` | UUUA → DDDA | **UUUA** |

Rows 2 and 4 are stricter than the line without the option. Row 2 is point 3 of the brief: any one of the filters may be the option's value. In row 4 `foo` may be the option's value, and then `sub/**/*` is the pattern, which D-P011 checks.

A search whose readings all name another folder isn't denied for a file in the project: `rg --zz -e foo -g klink src` stays UUUA.

## What changed
A search with an unknown option was read as "every word is a path", its filters after the option were dropped, and the call was only Unread. It still is, but the search is now also read **in doubt**, and what that finds is added.

- **`v4/tools.rs`, `read_search_in_doubt`**: one pass over the words that follows every reading at once. An unknown option takes no value, the rest of its word, or the next word. The state is a set of at most 16 readings (`Readings`). It gives the filters the effects leave out, whether some reading is recursive or follows links, and whether some reading names no tree (then the cwd is searched). It returns `None` when every option is known and in its place.
- **`v4/paths/command.rs`, `check_search_in_doubt`** checks three things: the paths and trees with the wider recursion and links; each filter alone on each tree; and D-P011's word check on the words that became paths. The last keeps `HitSource::SearchWord`, so it stays off under Full Access.
- **`hits_past_git_grep`**: a `git grep` Atrium can't read counts as one of P1's Unread parts, and then no `cd` of the line is followed. Such a line, if it has a `cd`, is read once more with its `cd`s followed; only the hard denies of that reading count.
- **`v4/paths/recursive.rs`, `check_filters_alone`** and **`v4/tools/trees.rs`, `git_option_unknown`** are small helpers.

**Why no verdict gets weaker.** The old reading runs as before, on the same budget and caps. From the new checks only `HardDenyHit` results are kept and appended. A new check that runs out says nothing, so it can't turn an Allow into an Ask either.

### For the reviewer: what only moves in `paths/command.rs`
The diff is about 650 lines added and 160 removed. No behaviour change is intended in these parts:
- The `search_*` fields of `ExecCtx` are now `struct SearchWords`. `search_word_hits` and `check_search_word` do the same with it.
- `first_name_exists` was cut out of `search_word_hits`, `subject_targets` out of `last_known_checks`.
- The body of `resolve_command_targets_impl` is now `resolve_as_read`; the old name calls it and adds `hits_past_git_grep`.

New: `InDoubt`, `Share`, `check_search_in_doubt`, `doubt_roots`, `doubt_path_hits`, `doubt_filter_hits`, `is_cwd`, `keep_hard_denies`, `hits_past_git_grep`, and the call in `exec_unit_sequence`.

## The issue's table, measured
Real gate, macOS, before = `41759b67`. At the project unless the line has a `cd`; those start in HOME.

| Line | Before | After |
|---|---|---|
| `grep -r --include=.npmrc token ~` | DDDD | DDDD |
| `grep -r --exclude-from x --include=.npmrc token ~` | UUUA | DDDD |
| `grep -r --exclude-from x --include=klink foo .` | UUUA | DDDD |
| `rg -g .npmrc token ~` | DDDD | DDDD |
| `rg --zz-unknown -g .npmrc README.md ~` | UUUA | DDDD |
| `rg --ignore-file x -g .npmrc token ~` | UUUA | DDDD |
| `rg -e '^' --ignore-file x -g klink .` | UUUA | DDDD |
| `grep -e '^' --label sub/**/klink empty` | DDDA | DDDA |
| `grep --exclude-from x -e '^' --label sub/**/klink empty` | UUUA | DDDA |
| `rg --ignore-file x -e '^' -m sub/**/klink empty` | UUUA | DDDA |
| `git grep --no-index -f x -e '^' --max-depth sub/**/klink empty` | UUUA | DDDA |
| `cd proj && grep --exclude-from x -dsub/klink '^' empty` | UUUU | DDDU |
| `cd proj && rg --ignore-file x -msub/klink '^' empty` | UUUU | DDDU |
| `cd proj && git grep --no-index -f x -msub/klink '^' empty` | UUUU | DDDU |
| `cd proj && git grep --no-index -f x '^' sub/klink` | UUUU | DDDD |
| `cd proj && git grep --no-index --zz x README.md; cat sub/klink` | UUUU | DDDD |

The `grep` rows of `the_lines_of_the_issue` are the same for `egrep`, `fgrep`, `zgrep`, `ggrep` and `rgrep`.

**A wider comparison** (scratch, not in the branch): 31 lines, 17 forms of the option, in every place, in Home and under Full Access, at the project and after a `cd`. Before, 2,176 of the 8,092 lines that should be denied weren't; after, none. Every verdict that changed became `D`. This ran on `b8d118ba`. After the later change to `Readings` I ran another matrix (the 30 lines of `DENIED`, 21 forms, same places): none lost. I didn't repeat the comparison of the non-denied lines there; the tests' ordinary lines cover it.

**More lines that were lost and are now denied:** letters after an unknown one (`grep -kR '^' .`, `rg -kL '^' .`, `rg -kgklink '^' .`: UUUA → DDDD), and options after an operand (`grep -r token ~ --include=.npmrc`: UUUA → DDDD; `grep sub/**/klink empty -n`: UUUA → DDDA).

**Not a gap:** `grep --unknown=sub/**/klink '^' empty` stays UUUA. The shell doesn't expand that word, and it isn't denied with a known `--label=` either.

## Cost
- Only a search with an unknown or late option pays. Any other line pays a look at its effects.
- Reading in doubt is linear in the line: each word is charged its length plus 64 before it is read.
- The paths, the filters and the words each have a budget as large as the call's, and fresh caps. All are per line, not per command. A doubtful `git grep` with a `cd` adds one more reading, on its own budget, with its own three.
- **So the worst case is about 4 budgets instead of 1, or 8 with such a `git grep`.** §8 of the contract says "one compute budget per check". These run beside it, because sharing it would make ordinary searches newly ask. If the contract should say so, that is a contract change for you.
- An ordinary line doesn't become Exhausted: running out here is silent. The price is that a filter in a very big tree may go unchecked. Names are checked before patterns, on every tree, so that `-g '*.rs'` can't use up the budget of `-g .npmrc`.

Measured, debug build, busy machine (load 12), best of 5, Home; 9,000 files in the project:

| Line | Before | After |
|---|---|---|
| `rg foo .` (no unknown option) | 10 ms | 16 ms (noise, I think: this line does no new work) |
| `rg --zz foo .` | 18 ms | 42 ms |
| `rg --zz -g '*.rs' foo .` | 17 ms | 271 ms |
| `rg --zz` + 200 filters | 57 ms | 244 ms |
| `rg --zz` + 1,300 `-e` | 138 ms | 351 ms |
| 100 × `rg --zz -g '*.rs' foo .` | 82 ms | 396 ms |
| `rg --zz` + 1,300 filters and folders (25 KB) | 161 ms | 791 ms |

An earlier, noisier run on `b8d118ba` had lines of 20 to 30 KB at up to 920 ms (394 ms before).

## Point 8: the same gap elsewhere
Measured with `--zz-unknown`, `--zz-unknown=x` and `--zz-unknown x`.

- **At the project, none found**: `find`, `fd`, `ls`, `tree`, `tar`, `cp`, `rsync`, `sed`, `awk`, `cat`, `head`, `sort`, `wc`, `diff`, `zip`, `jq`, `curl`, `xxd`, `ln`, `mv`, `chmod`, `du`, `tee`, `dd`, `base64`, `xargs`, `git diff`, `log`, `add`, `archive`.
- **After a `cd`, these lose a hard deny (DDDD → UUUU). Not fixed; they need a new issue:**
  - `cd proj && sed --zz-unknown -n p sub/klink`
  - `cd proj && git diff --no-index --zz-unknown sub/klink README.md`
  - `cd proj && git log --zz-unknown -- sub/klink`
  - `cd proj && git add --zz-unknown sub/klink`
  - `cd proj && git archive --zz-unknown --add-file=sub/klink HEAD`
  - `cd proj && git diff --zz-unknown; cat sub/klink`

  They ask, and never run by themselves, also under Full Access (a `cd` always asks, D-219). Cause: in `v4/evaluate.rs` the Unread reasons of a conditional runner (`git`, `sed`) count as P1 Unread, and then no `cd` is followed. A fix there would also replace `hits_past_git_grep`.

## Tests and the change that must make each fail
`crates/atrium-core/tests/issue122_unknown_option.rs` (10 tests, real gate, Full Access asked directly). With `src` of `41759b67`, 9 fail; `an_ordinary_search_keeps_its_verdict` passes, as it should.

I made each of these changes and saw the named tests fail. The ones marked * I made on the code of `1e0a47c0`, before `Readings`; the lines they change are the same now.

| Change | Fails |
|---|---|
| `check_search_in_doubt`: drop the call of `doubt_filter_hits` * | all but `an_ordinary_search_keeps_its_verdict` |
| Drop the call of `doubt_path_hits` * | `letters_after_an_unknown_one`, `a_long_line_loses_nothing` |
| Skip the loop with `out.words.check` * | `the_lines_of_the_issue`, `after_a_cd`, `an_option_after_an_operand`, `whatever_its_value_looks_like`, `wherever_the_option_stands` |
| `search_word_hits`: don't set `HitSource::SearchWord` * | `the_lines_of_the_issue`, `after_a_cd`, `an_option_after_an_operand` |
| `hits_past_git_grep`: always return nothing * | `after_a_cd` |
| Push `Exhausted` when `doubt_filter_hits` runs out * | `a_big_tree_is_no_new_ask` |
| `filters: [patterns, names]` * | `a_big_tree_is_no_new_ask` |
| `case_in_doubt` always false * | `a_filter_after_it_only_adds` |
| `doubt_path_hits`: `&[]` for `&eff.filters` * | `a_filter_after_it_only_adds` |
| `doubt_roots`: no `first_name_exists` skip * | `a_long_line_loses_nothing` |
| `search_in_doubt`: `break` at an unknown letter * | `letters_after_an_unknown_one` |
| Drop `doubt \|= operand_seen && tool_name != "rg"` * | `an_option_after_an_operand` |
| `may_name_no_tree: true` | `an_ordinary_search_keeps_its_verdict` |
| `may_name_no_tree: false` | `a_filter_after_it_only_adds`, `after_a_cd`, `whatever_its_value_looks_like`, `wherever_the_option_stands` |
| An unknown option always takes the next word | 7 tests, among them `the_lines_of_the_issue` and `wherever_the_option_stands` |
| Push `Exhausted` for every search in doubt * | `an_ordinary_search_keeps_its_verdict` |

`v4/tools/tests.rs`: `a_search_is_read_in_doubt_only_with_an_unknown_option`. I made no change against this one. By reading, it fails when `if !doubt { return Ok(None) }` goes, or with either `may_name_no_tree` change above.

## To verify
```
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo test --locked -j 3 -p atrium-core --test issue122_unknown_option
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo test --locked -j 3 -p atrium-core --lib policy::v4
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo test --locked -j 3 -p atrium-core
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo clippy --locked -j 3 -p atrium-core --all-targets
cargo fmt --all --check
```
I ran the first (10 pass, about 12 s), the unit tests of `policy::v4::paths` (132) and `policy::v4::tools` (19), clippy and fmt: all clean.

## Not checked, and doubts
- **Not run:** the full suite, any other integration test, the comparison with `dev`, anything on Linux, a release build. The branch isn't merged with the `dev` that has #28, so nothing was measured together with it.
- `a_big_tree_is_no_new_ask` makes 3,000 files and needs `rg -g '*.rs' foo .` to run out (`XXXX`). If the caps grow, that line of the test needs a bigger tree.
- A pattern filter in a very big tree can still go unchecked, silently. The search then keeps its old verdict: Ask, or Allow under Full Access.
- `hits_past_git_grep` reads the `cd`s as if P1 had no Unread part, also when another command of the line caused one. So a line with a doubtful `git grep` can be denied for a path that only counts if the `cd` works. It asked before.
- `hits_past_git_grep` doesn't run when P1 found parentheses it can't read (`p1_parens`). I measured no such line.
