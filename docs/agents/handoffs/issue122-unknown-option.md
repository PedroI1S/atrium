# issue122-unknown-option handoff (rework round 5)

Verdicts are written as four letters: Home, Home with a prefix rule on the tool, Home with an Any rule, Full Access. `D` = credential hard deny, `!` = another hard deny (Atrium's own data, disk wipe), `A` = Allow, `U` = Ask because the call is Unread, `X` = Ask because a budget ran out. "Before" is `dev` as merged in `5bb616f1`.

## Rework round 5
Review: `docs/agents/reviews/issue122-unknown-option-round5.md`. Both findings are right, and fixed.

| # | What it was | Done | Test |
|---|---|---|---|
| 1 | Right: known letters counted towards the 64, and what the other readers no longer reach behind the 64th was not added. The `--` in `git_grep_tails` too, and that one lost short lines as well: `git grep --no-index --zz -- -kfsub/klink empty`. | `attached_tails` counts only unlisted letters, and adds every value behind the 64th letter. `git_grep_tails` goes on after a `--`. | `a_value_attached_behind_many_letters` |
| 2 | Right: the folder was joined and folded again for every word. | `Ways` keeps, for the last folder asked about, the names on the way to a protected one. A word costs its lookup and the folding of its first name. The second step (each first name looked up once) was not needed. | `a_long_line_loses_nothing`, with 2,000 back and the long names behind a `cd` |

**One step beyond the review in finding 1.** With its rule, 64 different or equal unknown letters still hid the next one: `git grep --no-index -<64 × k>fsub/klink empty` stayed an Allow. Now a letter is always looked at where it first comes, and only repeated ones (and letters outside ASCII) count to 64. What is left: the value behind the 65th or later unknown letter outside ASCII, when no listed or ASCII letter comes after it (`git grep '-<70 Greek letters>sub/klink'` is `UUUA`).

**A name the system refuses.** "File name too long" was taken for "may be there", and its whole path was resolved for nothing. Now it isn't there. With that, `longer_than_a_name` of round 4 only saved a copy, but it stood behind it. The check is in `tail_word` now, in front of the copy, and the function and its unit test are gone.

**The same two faults elsewhere:**
- After an unknown option of `git grep`, the whole line was read again under `git`'s table. It isn't any more (`git_option_unknown` is gone).
- A very long word was charged in full for each value it may hold. Now only for the ends short enough to be a path.

### The 93 lines of round 4
All are hard denies again. I ran round 4's 2,304 lines once more on four trees, and a second time with the names in quotes:

| Set | `D` now | Against `ced05b18` | Against round 3 | Against `dev` |
|---|---|---|---|---|
| as in round 4, no quotes | 1,800 (504 `X`) | 99 `X` → `D` | the same | 1,410 newly denied; the 504 are `X` there too |
| the same names in quotes | 2,304, all | 249 `X` → `D` | the same | 1,820 newly denied |

(99, not 93: I had to write the scan again, and it isn't the same to the byte.)

**Still lost: some of the 504.** All have 80 or more long names **without quotes**. The call's own budget is gone before the search is read, so there is nothing to read in doubt; 16 times the extra budget changes nothing. I measured 168 of these pairs with and without `--zz`: 72 ask with it, and 24 of those are a hard deny without it, all with `-e <name>`. `dev` asks for them as well. None is an Allow.

### Verdicts compared
Scratch, not in the branch, 31,454 lines. **Nothing is weaker** than `ced05b18`, round 3 or `dev`, and no line that ran newly asks.

| Set | Lines | Against `ced05b18` | Against `dev` |
|---|---|---|---|
| clusters of 0 to 130 known letters, `k` in front, in the middle, at the end or not at all, three forms of `--` | 22,008 | 6,416 `U` → `D` | 17,740 `U` → `D` |
| long names (the two sets above, and one more of 2,304) | 6,912 | 581 `X` → `D` | 5,056 → `D` |
| 200 to 2,000 words of 8 kinds, 4 tools | 1,536 | 84 `X` → `D` | 357 → `D`, 1 `U` → `X` |
| 10 to 320 commands before the search | 432 | the same | 196 → `D` |
| words read once (many filters, existing files, words up to 120 KB) | 504 | 48 gain a deny, 7 `X` → `U` | 198 gain a deny |
| single lines, in four settings | 62 | 14 gain a deny | 27 gain a deny |

- Where the cluster without `k` is denied (9,270 lines with `k`), none with it is lost. `ced05b18` lost 75.
- Of the 208 long lines of `rg` that are denied without `--zz`, one is not with it; `ced05b18` lost 25. It is the first row here:

| Still lost, behind `cd proj && git --zz-unknown log;` | Without `--zz` |
|---|---|
| `rg --zz` + 800 × `-e w` + `sub/klink`: `X` | `D` |
| `rg --zz foo` + 400, 800 or 1,200 × `-g x` + `sub/klink`: `X` | `D` |

  The first reading spends the call's own budget, so the second one never gets to the search. This is the limit of §8, and `ced05b18` had it too.
- The `U` → `X` is `rg --zz` + 800 × `/x` + `-L .` behind the same `cd`. It asks either way, and did at `ced05b18`.

### Each new rule taken out once
| Change | Fails |
|---|---|
| Every letter counts to the limit | `a_value_attached_behind_many_letters` |
| Every unlisted letter counts (the review's rule) | the same |
| Nothing added behind the 64th | the same |
| `git grep`: words after `--` taken as read by the others | the same |
| `git grep`: stops at `--` | the same |
| The folder folded for every word | `a_long_line_loses_nothing` |
| A refused name resolved | the same |
| No names on the way to a protected one | `a_protected_folder_that_is_not_there_yet`, `an_attached_path_that_is_not_there` |
| The name not folded | `an_attached_path_that_is_not_there` |
| A long end copied first | `long_words_leave_the_tree_its_share` |
| Each end of a long word charged the whole word | the same |
| `git grep` read again under `git`'s table | the same |

## Rework round 4
Review: `docs/agents/reviews/issue122-unknown-option-round4.md`. Both findings are right, and fixed.

| # | What it was | Done | Test |
|---|---|---|---|
| 1 | Right: `may_name` skipped every name over 255 bytes, and macOS allows more. | Every name is looked up, and the system says whether it is too long. (Round 4 had a rule for it, `longer_than_a_name`; round 5 took it out again, with its unit test.) | `a_name_only_macos_allows` (macOS only), `a_long_name_that_is_not_there` |
| 2 | Right: a D-P011 hit of the second reading was recorded under Full Access, where it denies nothing. | `hard_deny_in` says whether a hit denies in a preset, for `decide_clear` and `read_behind_cd` alike. In `decide_clear` only the condition moved. | `p2_tests::issue122_a_second_reading_records_only_denies` |

**Why the length as written doesn't tell.** The coordinator's rule for finding 1 also skipped a UTF-8 name of 256 to 765 bytes with more than 255 UTF-16 units. Measured on this Mac (APFS, macOS 27.0.1), such a name can find a file:

| File on disk | Looked up as | Units as written | Found |
|---|---|---|---|
| `é` × 200 | `e` and U+0301, × 200 | 400 | yes |
| `é` × 255 | the same, × 255 (765 bytes) | 510 | yes |
| `が` × 128 | `か` and U+3099, × 128 (768 bytes) | 256 | no, "File name too long" |
| `ß` × 128 | `ss` × 128 (256 bytes, ASCII) | 256 | no, "File name too long" |

macOS counts the units after composing the name, and refuses any spelling over 765 bytes. So the units as written don't tell, and with that rule `rg --zz -g klink foo '<e and U+0301, 255 times>'` was still an Allow. A name the system refuses is looked up in vain, and that ends it.

**Cost.** In round 4, 93 lines with 80 or more such names went from `D` to `X`. That was finding 2 of round 5; see there.

**Other length limits in the new code:** `SEARCH_MAX_PATH` (4,096 bytes for a whole path) is Linux's; macOS stops at 1,024, so it skips nothing that can be opened. `TAIL_MAX_LETTERS` was wrong in another way: see round 5, finding 1. `SEARCH_MAX_NAME` is now only used by D-P011's `search_word_hits`, as on `dev`, and is for the follow-up issue.

**Verdicts with D-P011 words** (655 lines in four settings: 5 first commands × 17 searches × 3 kinds of `cd` in 2 folders, plus long lines): the same as round 3, line by line. Against `dev`: denies, and the known new ask of `git --zz x grep` in the home folder. I found no line whose notice finding 2 had changed; the test compares the records.

**The tests' home is now 100 bytes long everywhere.** In round 3 I wrote that the long lines also passed with other temp paths. That was wrong: I had set `TMPDIR`, which these tests don't use. With a build folder 71 bytes longer, five of them failed, because a lookup costs its path's length. It is a fault of the tests, not of the gate. `World` now gives its home a fixed length, the word counts are set again by where each verdict changes on this branch, `d133b502`, `4fe43799` and `dev`, and the closest one looks for its length itself. They pass with a build folder of 20 and of 68 bytes, and on one thread. Above about 70 bytes they can fail again.

| Change | Fails |
|---|---|
| Every name over 255 bytes skipped (round 3) | `a_name_only_macos_allows` |
| The units of the name as written counted | the same |
| Every hit of the second reading handed on | `issue122_a_second_reading_records_only_denies` |
| A D-P011 word denies under Full Access too | the same, and five of `the_lines_of_the_issue` and its like |

With the new word counts I also took out again the six rules of round 3 whose tests depend on a length (values, hooks, budget, caps, only denies kept, Deny rules when the checks ran out). Each still fails its test.

## Rework round 3
Review: `docs/agents/reviews/issue122-unknown-option-round3.md`. All three findings are right, and fixed.

| # | What it was | Done | Test |
|---|---|---|---|
| 1 | Right: cutting the attached values out was charged to all that was left. But the review's lines were lost **before** that stage, in two other places (below). | The words stage is a stage like the others and only sees its own budget (`doubt_words`), so no stage can spend another's. The two other places are fixed too. | `long_words_leave_the_tree_its_share` |
| 2 | Right, all three cases. | `before_cd` is a parameter of `exec_unit_sequence`, so each shell has its own. The values, the hooks and the searches in doubt get only the units that the second reading read. | `p2_tests::issue122_at_most_one_extra_budget`, `a_cd_in_a_shell_of_its_own` |
| 3 | Right. | The second reading works on copies of the call's budget and caps, and gives back only hard denies and a winning Deny rule. | `a_second_reading_that_runs_out_says_nothing` |

**Finding 1, the two other places.** With 25 words of `-`, 64 dots and 4,000 `a`, stage 1 ran out while the search was still being read, so stages 3 and 4 had no tree at all to look at. On `d133b502`, `-g klink .` asked (`X`) from 6 such words on, or from 3 behind a followed `cd`. `-L .` was `D` there and on `dev` for these words, because the call's own pass finds the link; for one of the 5 kinds of long words it was `X` on both, and is `D` now.
- `search_in_doubt` and `attached_tails` looked at every row of the option table for each letter of a word, about 180 units a letter. The table is now set up by letter once per search (`by_letter`), and a letter costs one step.
- `may_name` joined and folded names of 4,000 bytes. Now a value attached to an option isn't even copied when it is too long for a name (`tail_word`), and a name the system refuses isn't folded.

`dev` asks (`X`) for all these lines with `-g`, so this was no deny `dev` has. The hard deny now holds for 5 kinds of such words up to the longest line there is.

**The two guards no test caught.** Keeping only hard denies is now what makes finding 3 right, and a test fails without it. "Only when no rule has won" is gone as a condition: the first reading's answer simply comes first (`deny.or(…)`), so a second one can't replace it.

### The budgets now
| | Worst case |
|---|---|
| The call's own | One. The second reading has a copy of what the first left, so the two together spend at most one (then `decide` looks at the parts once, as before). |
| Searches in doubt | One extra in all: one reading has all of it, or two have half each. |
| Filesystem caps | The call's own set, shared the same way. Each of the four stages has a fresh set, in each reading, as before; the extra budget bounds them. |

`issue122_at_most_one_extra_budget` counts what each reading is given over a whole evaluation, for the review's first line, for two nested shells (one in the other, and one after the other), and for searches before, behind and inside. A second reading is given something only for a search it really read. Such a search has a last known folder in the first reading, which then takes only half. If the first reading ran out before that, the copy has run out too and the second one stops at once.

### Verdicts compared with `d133b502` and `dev` (`ee14670f`)
Scratch, not in the branch, 13,181 lines. The sets are those of the last step plus the review's lines, by length.

| Set | Lines | Against `d133b502` | Against `dev` |
|---|---|---|---|
| long lines, link in the start folder | 324 | the same | **the same** (291 denied) |
| long lines, link in the new folder | 324 | 34 `X` → `U` | 119 `U` → `D` |
| long lines of 20 other shapes | 240 | 15 `X` → `U` | 16 `X` → `D`, 43 `U` → deny |
| the review's lines, 1 to 30 words or 50 to 1,300 | 298 | 46 `X` → `D`, 15 `X` → `U` | 45 `X` → `D`, 78 `U` → deny |
| long words of 5 kinds | 40 | 31 `X` → `D` | 31 `X` → `D` |
| trees of 200 to 3,000 files | 119 | the same | 42 `U` → deny, 8 `U` → `X` |
| Deny rules with a path scope | 352 | the same | 24 `U` → `!` |
| pairs, in Home, Home with an Any rule, Full Access | 11,484 | the same | denies, and the new ask of `git --zz x grep` in the home folder (below) |

- **Nothing is weaker** than `dev` or `d133b502`, and **nothing newly asks** compared with `d133b502`.
- **Notice:** every change against `d133b502` is `X` → `U`, back to what `dev` says. The only `U` → `X` left against `dev` are 8 searches of a big tree with a `cd` and a filter, such as `cd proj && git --zz log; rg --zz -g '*.rs' foo .` from 800 files. There it is the filter's walk that runs out in the first reading, as in kind 1 of "For Pedro". The call asks on `dev` as well.
- In 42 pairs (14 lines in 3 settings) another hard deny is named first: `sh -c 'cd proj; cat newlink'; git --zz-unknown log; echo x > homedev` is a credential deny instead of the disk's. This is so since `d133b502` or before.
- Deny rules by path or by scope behind lines of 50 to 1,175 words (552 more lines): 68 `X` → `U` against `d133b502`, 196 `U` → `!` against `dev`, nothing else.
- A scoped Deny rule on 3,780 more lines denies exactly where the line without the option is denied (148), as at `d133b502`.

**Still read twice:** `dev::check_command` goes over the best-effort units of the whole line in the second reading, also those in front of the `cd`. They are a list of their own, and the first reading's facts are left out for them, so this can't add a deny, only cost. It shows only at the far end: with `sh -c 'cat k=/x0 …'` before the `cd`, a write behind it is denied up to 500 values and a read up to 600. `dev` asks for both at any length.

### Each new rule of round 3 taken out once
| Change | Fails |
|---|---|
| One `before_cd` for all shells | `a_cd_in_a_shell_of_its_own`, `p2_tests::issue122_at_most_one_extra_budget` |
| The searches in front of the `cd` read in doubt again | `p2_tests::issue122_at_most_one_extra_budget` |
| Each reading has a whole extra budget | the same |
| The values of every unit handed on | `a_cd_in_a_shell_of_its_own` |
| The hooks of every unit handed on | the same |
| The words stage may spend all that is left | `long_words_leave_the_tree_its_share` |
| A look at every row for each letter | the same |
| The second reading on the call's budget | `a_second_reading_that_runs_out_says_nothing` |
| The second reading on the call's caps | the same |
| All it finds is kept, not only hard denies | the same |
| The Deny rules not asked again | `a_deny_rule_after_a_followed_cd` |
| The Deny rules not asked when `dev`'s checks ran out | the same |

`p2_tests::issue122_two_readings_share_the_extra_budget` is gone. It looked for the length at which half the budget runs out, which moved when reading a search got cheaper. The new test counts instead.

## The step before the third review: `dev`'s reading first, the followed `cd` in a second one
(Points 2 and 3 as they are after round 3.)

A long line after a followed `cd` lost a deny `dev` has (`cd proj && git --zz-unknown log; cat w0 … w799; cat homelink`, with `homelink` in the **start** folder), because every word was looked up in both folders on one budget. Fixed the way the coordinator asked:

1. `evaluate.rs` does everything as `dev` does, with the `cd` stopping: P2, the values, the best-effort pass, the reserve, the rules, the check of a read-only home. `resolve_kv_hard_deny_aliases` and `command_hooks` do what they do on `dev`; their one new parameter (which units were read) is `None` here.
2. Then `read_behind_cd` reads the commands behind the first followed `cd` of each shell once more, in the folder it leads to, on a copy of what is left of the budget: P2, the values, the hooks and `dev`'s checks of what is written.
3. It gives back only its hard denies and the Deny rule that wins over its paths. Nothing else from it reaches the call, not even that it ran out.

It runs only when the call has a `cd` (`changes_dir`, D-218) and every Unread reason of P1 is an option the hook doesn't know. **Such a call asks in every preset anyway**, by D-218 and whatever rule there is, so the second reading can only turn an ask into a deny.

**Taken out:** `second_looks`, the "folder before the first `cd`" part (`first_cwd`, `initial_first`, `looks`, `cd_in_doubt`), the second look of the value pass with its skips, `cd_stops`, and the cap on cutting attached values. In its place: `read_behind_cd`, and `before_cd` in P2, which leaves out the words in front of the `cd`.

**The searches in doubt** still have one extra budget in all. A call that may be read twice gives each reading half of it.

### Long lines compared with `dev`
Scratch, not in the branch. 100 to 1,200 words in steps of 100, words `wN`, `k=wN` and `src/lib/main_N.rs`, the protected name as ` name`, ` k=name` and `; cat name`, at the front, in the middle and at the end, Full Access:

| Link in | Lines | `dev` denies | Now | `69859425` |
|---|---|---|---|---|
| the start folder | 324 | 291 | **the same 291** | 237 |
| the new folder | 324 | 0 (all ask) | 118 | 231 |

So no `dev` deny is lost at any length. The same holds for 114 lines in steps of 8 around the lengths where `dev` itself gives up, and for 240 long lines of 20 other shapes (writes, `dd`, words before the `cd`, `rg`, `git grep`, `sh -c`, two `cd`s). There 16 lines with `rg` that ran out on `dev` are now denied.

**Weaker than `69859425`, never than `dev`:** a protected name that only the **new** folder has, on a long line, asks from a shorter length on. `dev` asks for these at every length.

| Protected name in the new folder | `69859425` asks from | Now |
|---|---|---|
| behind `wN` words | 800, or never up to 1,200 | 600 to 800 |
| behind `src/lib/main_N.rs` words | 700, or later | 500 to 700 |
| behind `k=wN` words | 300 to 800, or later | 300 to 500 |
| `; echo x > sub/devlink` after `wN` words | 700 | 500 |
| the same after `k=wN` words | 500 | 300 |

**Short lines:** 10,296 lines (26 forms of `cd` × 11 first commands × 36 second ones, in Home, Home with an Any rule and Full Access) give the same as `69859425`, letter for letter. So do 98 searches of trees with 200 to 3,000 files. **Nothing newly asks** compared with `69859425`. Compared with `dev`, the new asks are the two kinds under "For Pedro" below.

**Found on the way:** my first version let a Deny rule with a path scope deny `sh -c 'cd -; cat a'; cd proj && git --zz-unknown log; cat README.md`, though nobody knows where `a` is. It is fixed and tested. 3,780 lines with such a rule now give a deny exactly where the same line without the option gives one.

### Each new rule of that step taken out once
| Change | Fails |
|---|---|
| The followed `cd` read first (`69859425`'s `src`) | `a_long_line_after_a_followed_cd` |
| The words before the `cd` read again | the same |
| No values in the second reading | that one and 4 more |
| No `dev` checks in the second reading | that one, `a_second_command_after_the_cd` |
| Any Unread reason is enough for a second reading | `a_cd_that_may_not_run` |
| A second reading without a `cd` too | `a_long_line_without_a_cd_is_read_once` |
| The Deny rules not asked again | `a_deny_rule_after_a_followed_cd` |
| Every target without a folder dropped, or none | the same |
| An attached path must be on disk (no `may_name`) | `an_attached_path_that_is_not_there` |

**The rules of round 2 that no test caught:** the two of the second look (absolute values, globs) are gone with it. `may_name` has a test now. I also took out the cap on cutting attached values, because no line of mine showed it. That was wrong: it is finding 1 of round 3.

## Rework round 2
(The second look that row 2 and "The price of finding 2" describe is gone; see above.)

| # | What it was | Done | Test |
|---|---|---|---|
| 1 | Right, but only after a `cd`. `cd proj && rg -kfsub/klink empty` was DDDU and `… -.fsub/klink …` UUUU. In the start folder Neon's own lines are `DDDD` for me on `4fe43799` and on `a698f9c9`: the best-effort pass reads every end of a cluster there, even for `echo -kfsub/klink`. | Fixed for every short option with a value, below. | `a_value_attached_behind_an_unknown_letter` |
| 2 | Right. | The value pass now reads the folder before the `cd` first, on the whole budget, as `dev` does. The second look runs only when a unit has two folders, only for those units, without absolute and `~` values and without globs, on half of what is left. A glob match is looked up only in the folder it was expanded in. | `a_long_line_after_a_followed_cd` (the first one is replaced), `a_globbed_value_in_its_own_folder` |
| 3 | Right: `cp` has the gap. My lines were denied only because the walk of `~` and `sub` found the link. | Point 8 is corrected. | |

**Finding 1, the whole kind** (all after a `cd`):
- A path (`-f` of `rg` and the `grep` family; for `git grep` the value of any letter its list lacks, so `-f` and `-O` too) is now a file the search reads, so it is denied in every preset.
- Any other value (`-e`, `-g`, `-m`, `-A`, …) behind a character that is no ASCII letter or digit (`.`, `%`, `'é'`) goes to D-P011, so it is denied where the plain line is, and not under Full Access. Behind a letter or a digit it already was.
- With `=` (`-kf=sub/klink`) nothing was lost: the `key=value` pass reads it.
- An `é` **outside quotes**, or `$'\xff'`, anywhere on the line makes §3 read none of it. `cd sub && rg -fklink é ../empty` is `UUUU` with no unknown option, so this isn't the gap of this issue. A word with a byte that isn't UTF-8 can't reach the model.

**The price of finding 2:** at a few lengths (300 to 340 `k=w` words in one scan) `… k=sub/klink`, a link only the **new** folder has, was denied at `4fe43799` and now asks. `dev` never denied it. With a larger share for the second look these come back, but then the write targets are lost at 360 to 400 words, which is what the finding was about.

**Newly denied compared with `4fe43799`:** 80 of 4,956 generated lines, all after a `cd`, and all name a protected file behind such a cluster, such as `cd proj && rg -.fsub/klink foo src` or `cd proj && git grep --no-index -..npmrc foo src`. **Nothing newly asks**, and no ordinary line is newly denied. In the same lines nothing is weaker than `4fe43799` or `dev`. (They are 6 tools × 25 clusters × 16 values in two folders, and 8 lines with a `cd` × 21 second commands, in Home and Full Access.)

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

## The findings of round 1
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
- **Finding 11.1, `cp`: I was wrong to reject it.** See round 2, finding 3, and point 8.
- **Finding 11.3, `rg --zz foo -- sub/**/*`.** It is rightly denied (`DDDA`): `--zz` may take `foo`, and then the first word after `--` is the pattern. The other three lines of that point were wrong denies and are fixed.

**Found while testing:** a line with some hundred `-e w` words spent the folder opens that all walks of a call share, so `rg --zz` + 500 × `-e w` + `-L .` asked (`X`) though the plain line is denied. Fixed (`walk_ran_short`), test `a_long_line_loses_nothing`.

## What changed
- **`v4/evaluate.rs`**: a `cd` that only an option the runner hook doesn't know (`git`, `sed`, `find`) stopped is followed in a second reading (`read_twice`, `read_behind_cd`; see the top). Any other Unread part of P1 still stops it. The call stays Unread as before.
- **Both folders count.** A line `dev` denied because a word was looked up in the start folder stays denied: that is the first reading. Test: `where_the_line_started`.
- **`sed`**: its table gives one reason both for an unknown option and for a script it can't clear, so both stop counting. Either way `sed` is a child and can't move the shell.
- **`v4/tools.rs`, `tools/options.rs`, `tools/trees.rs`**: `Readings`, `git_grep_in_doubt`, which words D-P011 must check, and the values attached behind an unknown letter (`Tail`, `attached_tails`).
- **`v4/paths/command.rs`, `searches_in_doubt`**: runs once per call, after the call's own checks, in four stages: (1) protected names against the filters on every tree, (2) D-P011's words, (3) paths, only those the call's own pass didn't cover, (4) the filters' walks, plain names before patterns. It only adds hard denies, and `Exhausted` when a stage runs out.
- **`v4/paths/recursive.rs`**: `names_over_probes`, `filter_name_hits`, `walk_filters_alone`.

**Only moved, for the reviewer:** in `recursive.rs`, the body of `check_filter_on_root_inner` is now `walk_selected` and `match_probes`, with `probe_matcher` and `match_hard_deny_probes` cut out of it. In `command.rs`, `SearchWords` holds the old `search_*` fields, and `first_name_exists` and `subject_targets` were cut out of other functions. The rest of the diff there is new behaviour.

## Budgets: one extra, and the sentence of §8 that would change
The searches in doubt have **one** extra budget as large as the call's, in fixed shares: 1/4 names, 1/8 words, 1/4 paths, the rest filters. So the worst case is 2 budgets (it was 4, or 8). When a call may be read twice, each reading has half of the extra one (counted by a test since round 3). Each stage also has fresh filesystem caps.

The sentence (`docs/contracts/m1-policy-rev4.md`, §8): "**One compute budget per check,** shared by lexing, unwrapping, expansion, matching and the best-effort pass." I didn't touch it; the coordinator is opening the contract issue. It would need "…; a search with an option Atrium can't read has one more, of the same size, for its other readings".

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
- A line with a `cd` followed past an unknown option has the commands behind that `cd` read twice. The second time is on a copy of what is left of the call's budget, so both together stay within one.

Debug build, Full Access, 9,000 files, busy machine:

| Line | `dev` | Branch |
|---|---|---|
| `rg foo .` | 27 ms (noisy) | 10 ms |
| `rg --zz foo .` | 43 ms (noisy) | 15 ms; round 0 walked twice |
| `rg --zz -g '*.rs' foo .` | 52 ms | 97 ms |
| `rg --zz` + 1,000 × `-e w` | 105 ms | 120 to 205 ms |
| `rg --zz` + 2,000 × `-e w` | 150 ms | 210 to 257 ms |

## Point 8: the same gap in other tools (issue #136)
Measured in `~/proj` with `sub/klink` in place, unless the line says "clean home" (no `sub/klink`). Neon found the `cp` lines on `dev` too; I measured them on the branch. Not touched here:

| Line | Verdict | Without the option |
|---|---|---|
| `install --zz-unknown .npmrc ~` | UUUA | DDDD |
| `install --zz-unknown klink sub` | UUUA | DDDD |
| `ln --zz-unknown .npmrc ~` | UUUA | DDDD |
| `ln --zz-unknown -s ../../.ssh/id_rsa sub/x` | UUUA | DDDD |
| `git --zz-unknown x diff --no-index ~/.local/share empty` | UUUA | !!!! |
| `cp --zz-unknown credentials ~/.aws/` | UUUA | DDDD |
| `cp --zz-unknown -t ~/.aws/ credentials` | UUUA | DDDD |
| `cp --zz-unknown .npmrc ~`, clean home | UUUU (Neon: UUUA) | DDDD |
| `grep -r --inc=klink foo .` (`--include` shortened) | UUUA | DDDD |

By reading, the `install`, `ln` and `cp` lines come from `derived_names`, which gives up at an unknown option. With `sub/klink` in place, `cp --zz-unknown .npmrc ~` is `DDDD` only because the walk of `~` finds that link.

The `grep` line is a search, but `--inc` is an option `grep` knows and Atrium reads as unknown: a shortened long option, which the brief doesn't name. `--glo=klink` is `UUUA` too, but `rg` takes no shortened options, so real `rg` refuses that line.

**Also there on `dev`, with no unknown option** (found in round 5, not in the table of #136): a value behind more than 64 known letters. `rg -<70 × n>fsub/klink empty` is `UUUA` and `rg -<70 × n>esub/klink empty` is `AAAA`, on `dev` and here. With an unknown letter in the cluster it is denied here.

**Now right through `evaluate.rs`:** the lines after a `cd` with `sed`, `find`, `git diff`, `log`, `add` and `archive` that were a gap in round 0 (`a_second_command_after_the_cd`).

## Tests and the change that makes each fail
`tests/issue122_unknown_option.rs` has 31 tests on the real gate (one for macOS only), Full Access asked directly. The changes of rounds 3 to 5 and of the step before them are in the tables at the top. With `dev`'s `src`, 17 of the 19 from round 1 fail. The two that pass guard what must not change: `a_cd_that_may_not_run` and `where_the_line_started`.

**Round 2**, each change made alone, on that round's `src` (the rows about the second look are gone with it):

| Change | Fails |
|---|---|
| Attached paths not read | `a_value_attached_behind_an_unknown_letter` |
| Other attached values not read | the same |
| Only paths kept behind a `.`, `%` or `é` | the same |
| `git grep`: an unlisted letter takes no path | the same |

**Round 1**, on that round's `src` (not repeated since; four rows about `cd_stops` and `second_looks` are gone with them):

| Change | Fails |
|---|---|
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

**A wider comparison with `dev`** (scratch, not in the branch): 27,900 lines × 4 settings. They pair 19 first commands (`git`, `sed`, `find`, `rg`, …, with and without an unknown option) with 45 second ones, joined by `;`, `&&` and `|`, and with `;` in the other order, after 8 forms of `cd`; plus 180 `git … grep` lines in 3 folders. No verdict got weaker. The only new asks under Full Access are `git --zz x grep` and its like in the home folder. This was round 1's code; the 4,956 lines above are round 2's.

Another 272 lines ran a search of a big tree after the followed `cd`, before or after a deny in the start folder: none lost.

## To verify
```
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo test --locked -j 3 -p atrium-core --test issue122_unknown_option
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo test --locked -j 3 -p atrium-core --lib policy::v4
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo test --locked -j 3 -p atrium-core
env CARGO_TARGET_DIR=/Users/pedro/.t-122 cargo clippy --locked -j 3 -p atrium-core --all-targets -- -D warnings
cargo fmt --all --check
```
I ran the first (31 pass, 14 to 17 s, also with a build folder of 68 bytes), the unit tests of `policy::v4::paths` (136), `::tools` (19) and `::evaluate` (64), clippy and fmt: all clean.

## Not checked, and doubts
- **Not run:** the full suite, any other integration test, anything on Linux, a release build. The times under "Cost" are from round 1.
- `a_long_line_after_a_followed_cd` has fixed lengths, about halfway between the one where `4fe43799` lost the deny and the one where `dev` does. The other long lines have fixed lengths too. The tests' home has a fixed length for that (round 4).
- On Linux, a non-ASCII name of 256 to 765 bytes gets "File name too long" from the lookup. I expect no change of verdict from it, and `a_long_name_that_is_not_there` checks it there, but I could only run it on macOS.
- The file counts above come from the budget's units, not from time, so they don't depend on the machine's speed. They do change with the length of the paths. I didn't measure them again in round 3; the trees of 200 to 3,000 files give the same verdicts as before it.
- `a_big_tree_asks_as_without_the_option` needs 3,000 files to run the budget out. If the budget grows, it needs a bigger tree.
- When the call's own pass runs out in one command, the commands after it aren't visited, and so not read in doubt either. The call asks (`X`), as on `dev`.
- `rg --zz` + 500 or more `-e w` with a harmless `src` asks (`X`) on `dev` and on the branch, though the plain line is allowed. Not changed.
