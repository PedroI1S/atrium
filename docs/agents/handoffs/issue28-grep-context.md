# issue28-grep-context handoff

Branch `agent/opus/issue28-grep-context`, issue 28. No contract change. Round 2.

**The issue is only partly done.** `dev`'s best-effort pass now finds a recursive search after a bare `--context` in either build's reading (point 4). The main table is unchanged: a bare `--context` still takes the next word, as GNU does. Point 3 waits for #122.

## Round 1's findings
1. **Right, fixed** as the reviewer proposed: the line is read once per build. The false blocks are gone, `grep --context 3 -e -r vault` too. On that line neither build is recursive: both take `-r` as the pattern.
2. **Right about `-dsub/klink`,** corrected below from the real gate. **Two of the suggested lines are wrong:** `grep --exclude-from x -dsub/**/klink '^' empty` and `rg --ignore-file x -msub/**/klink '^' empty` don't drop to Ask, they are a hard deny in every preset. The `cd proj && …` form does drop to Ask.
3. **Right, corrected** under "What is left for #28".

## What changed
- `v4/evaluate/dev/deny.rs`: `grep_recursive` reads the line as GNU does, with the same code as `dev`. If that says "not recursive" and a bare `--context` was read as an option, it reads the line again as macOS does, where `--context` takes no next word. Recursive or unknown in either reading counts. `GREP_VAL_L` is as on `dev`, plus a comment.
- `tests/m1_gate_r3_tools.rs`: three tests, `i28_*`, and a helper, `World::direct`. It asks each preset's gate directly; `at` and `cmd` can report another preset's answer for Full Access.
- The brief: narrowed, with the reason.

**It only adds hits.** The first reading is `dev`'s, and its "recursive" and "unknown" answers are returned as they are. The second can only turn a "no" into a "yes". The answer is used only to add hits (`UnitFacts::walks`; its other use, `lister`, is for `ls`).

**The charge.** `recursive_reader` charges every word's bytes plus 24 before the reading, and I didn't change it. There are at most two readings, each a single pass over those words, so the work stays linear in what was charged, at up to twice `dev`'s for the same charge. The charge itself is not doubled: that would mean changing `recursive_reader`, which is #109's. A line without a bare `--context` is read once, as before. A line that newly counts as recursive also costs one more comparison per path, so one already at the end of its budget could run out sooner.

## How each spelling is read
The same for `grep`, `egrep`, `fgrep`, `zgrep` and `ggrep`. `rgrep` shares the main table and is always recursive in `dev`'s pass.

| Spelling | macOS `grep` (tried) | Main table, before and after | `dev`'s pass, before | After |
|---|---|---|---|---|
| `-C NUM`, `-CNUM` | takes a value | value | value | value |
| `--context=NUM` | value attached | flag, takes no next word | the same | the same |
| `--context` | takes no next word | takes the next word (GNU) | takes the next word | read both ways |
| `--con`, `--cont`, `--conte`, `--contex`, with or without `=NUM` | as `--context` | unknown | unknown, counts as recursive | the same |

- `egrep`, `fgrep` and `zgrep` were tried on macOS with `--context`, `--context=1` and `--cont`: they read them as `grep` does. `--co` is ambiguous and refused.
- **Atrium is stricter than `grep` on shortened spellings, on purpose.** Reading `--contex=3` as `--context=3` would turn an Ask into Allow in Home and with an Any rule.

## Verdicts that change
No line newly asks, in any preset. `grep --context 3 foo README.md` is still Allow everywhere.

Some lines go from Allow (or Ask) to **hard deny in every preset, Full Access included**. macOS searches them recursively, and the path is one that a recursive search may not reach: a folder linked from `~/.ssh`, or a glob that matches a folder holding credentials.
- `grep -e x --context -r .` in such a folder, `grep -e x --context -r vault`, `grep -e x --context -r .config/gh*`
- the same with `-R`, and with `egrep`, `fgrep`, `zgrep` and `ggrep`
- `grep --context -e -- -r vault`

**One false block may remain, from reading the code:** `grep --context - vault`, where macOS takes `-` as the pattern. `dev`'s pass counts any lone `-` as unknown, even after `--` (`grep -- - vault`). I left that rule alone.

**Still open under Full Access on macOS,** as on `dev`: `grep -e '^' --context sub/klink` reads the key behind the link and is Allow. Outside Full Access D-P011 blocks it.

## Tests, and the change that must make each fail
"Applied" means the writer made the change, saw the failure and took it back.

1. `i28_a_bare_context_hides_no_recursive_search`
   - No second reading, which is `dev`'s behaviour (`(false, true) => Some(false)`). Applied: only the lines that macOS alone reads as recursive fail. So every Allow line of this test is Allow on `dev` too.
   - Lose the second reading's "unknown" (`is_some_and(|(r, _)| r)`). Applied: the `--context -R` line fails.
   - No GNU reading (`grep_recursive_as(args, false)?` first). Applied: the three `eval` lines fail.
   - Skip a word after `--context=NUM`. Applied: `--context=3 -- -r vault` fails.
   - `return None` for a bare `--context`. Applied: every Allow line with a bare `--context` fails.
   - Accept shortened names of `context`. Applied: `--cont vault` fails.
   - Round 1's reading (options go on after `--` and as values): the lines from `--context 3 -e -r vault` on should fail. Not applied.
   - Remove `C` from `GREP_VAL_S`: `-C -r vault` should fail. Not applied.
2. `i28_words_after_context_keep_their_hard_denies` passes on `dev` too; it guards against point 3 done before #122. The change is to remove `context` from `GREP_FLAGS`, keeping `-C`. Not applied, since that file isn't this task's; the unknown `--contex` in the same place was measured instead:
   - the three `--include` lines and `--context sub/**/klink` drop to Ask, and Allow under Full Access: they fail
   - `-dsub/klink` and `--context sub/klink` become a hard deny in every preset: their Full Access `Want::Allow` fails
   - `-R … --context 2` stays a hard deny. It, `--context=2 sub/klink` and `-C sub/klink` are controls.
3. `i28_context_spellings_keep_their_verdicts` passes on `dev` too. Not applied: if `flag_long` accepts unique prefixes, the `--contex` and `--cont` lines should become Allow; if `--context` is unknown, `grep --context 3 foo README.md` should ask in Home and with an Any rule.

## What was run
On macOS, by the writer: the three `i28_*` tests (pass), `cargo fmt --all` and `cargo check --locked --tests -p atrium-core` (clean).

By the coordinator, on macOS, at `c2b177b4`: all of `atrium-core` (1,010 passed, 0 failed, 1 ignored), fmt and clippy, all clean. The defects above that say "Not applied" were then applied, each alone, and caught:
- round 1's reading, and `C` removed from `GREP_VAL_S`: the first test;
- `context` removed from `GREP_FLAGS` (its long name changed, `-C` kept): all three tests;
- unique prefixes accepted in `flag_long`: the first and the third.

Linux: CI only.

```
env CARGO_TARGET_DIR=/Users/pedro/.t-28 cargo test --locked -p atrium-core --test m1_gate_r3_tools i28_
env CARGO_TARGET_DIR=/Users/pedro/.t-28 cargo test --locked -p atrium-core
env CARGO_TARGET_DIR=/Users/pedro/.t-28 cargo clippy --locked -p atrium-core --all-targets -- -D warnings
```

## For #122
**An option Atrium doesn't know makes a search lose two checks.** On `dev` today, for `rg`, the `grep` family and, for the second check, `git grep`. Measured with the real gate on this branch (macOS), asking each preset directly. `~/.npmrc` and `~/.ssh/id_rsa` exist, `~/proj/sub/klink` links to that key, and `~/proj/empty` is an empty folder. Lines run from `~/proj`, those with `cd proj` from `~`. "Not Full Access" is Home, Home with a prefix rule, and Home with an Any rule; they agree unless the table says otherwise.

**1. Filters are dropped.** `v4/tools.rs`, `classify_search`: `raw_filters.retain(…)` removes every filter after the unknown option, and with `unknown_before` the two-word form (`--include X`) is never recorded. So `check_filter_on_root` (`v4/paths/recursive.rs`) doesn't look for what the filter selects. `git grep` records no filters, so it doesn't have this gap (from the review, not measured).

| Line | Not Full Access | Full Access |
|---|---|---|
| `grep -r --include=.npmrc token ~` | Deny | Deny |
| `grep -r --exclude-from x --include=.npmrc token ~`, also with `--include .npmrc` | Ask | **Allow** |
| `grep -r -e '^' --include=klink .` | Deny | Deny |
| `grep -r -e '^' --exclude-from x --include=klink .` | Ask | **Allow** |
| `rg -g .npmrc token ~` | Deny | Deny |
| `rg --ignore-file x -g .npmrc token ~` | Ask | **Allow** |
| `rg -e '^' -g klink .` | Deny | Deny |
| `rg -e '^' --ignore-file x -g klink .` | Ask | **Allow** |

**2. D-P011's word check is skipped.** `v4/paths/command.rs`, the `if !is_path_role(role)` branch that calls `check_search_word`: after an unknown option every word gets the role `Path`, so the branch is not taken.

| Line | Not Full Access | Full Access |
|---|---|---|
| `grep -e '^' --label sub/**/klink empty` | Deny | Allow (D-P011) |
| `grep --exclude-from x -e '^' --label sub/**/klink empty` | **Ask** | Allow |
| `rg -e '^' -m sub/**/klink empty` | Deny | Allow |
| `rg --ignore-file x -e '^' -m sub/**/klink empty` | **Ask** | Allow |
| `git grep --no-index -e '^' --max-depth sub/**/klink empty` | Deny | Allow |
| `git grep --no-index -f x -e '^' --max-depth sub/**/klink empty` | **Ask** | Allow |
| `cd proj && grep -dsub/klink '^' empty` | Deny | Ask |
| `cd proj && grep --exclude-from x -dsub/klink '^' empty` | **Ask** | Ask |
| `cd proj && rg -msub/klink '^' empty` | Deny | Ask |
| `cd proj && rg --ignore-file x -msub/klink '^' empty` | **Ask** | Ask |

**Short clusters without `cd` get stricter, not weaker.** For the plain form the review traced why: the word becomes a path, and `dev`'s pass (`through_links`) follows it in every preset. I didn't trace the `**` form.

| Line | Not Full Access | Full Access |
|---|---|---|
| `grep -dsub/klink '^' empty` | Deny | Allow |
| `grep --exclude-from x -dsub/klink '^' empty` | Deny | Deny |
| `rg -msub/klink '^' empty` | Deny | Allow |
| `rg --ignore-file x -msub/klink '^' empty` | Deny | Deny |
| `grep -dsub/**/klink '^' empty` | Ask | Allow |
| `grep --exclude-from x -dsub/**/klink '^' empty` | Deny | Deny |
| `rg -msub/**/klink '^' empty` | Ask, or Allow with an Any rule | Allow |
| `rg --ignore-file x -msub/**/klink '^' empty` | Deny | Deny |

**What needs care when both checks are kept after an unknown option:**
- A kept filter must not narrow the check without it. `check_tree_root_steps` passes `!filters.is_empty()` to `walk_followed_links` and `walk_hard_links`, and more than one filter is only Unread. So it has to be an extra check beside the unfiltered one.
- Such a filter may really be the unknown option's value (`--exclude-from --include=x`), so it may add hits and never remove one.
- Under Full Access the unknown-option lines of the first table go from Allow to hard deny.

## What is left for #28, after #122
- `flag_long_budgeted` needs no change: `classify_search` keeps `eq_pos` and already branches on it in `match fspec.kind`. A new `FlagKind` is enough, handled there: with a value attached it is a plain flag; with `eq_pos.is_none()` it is an unknown option (`saw_unknown_flag` and `UnreadReason::UnknownFlag`).
- The other matches that list every `FlagKind` need an arm too: `attached_value_role` (`v4/evaluate.rs`), and the renderers and tests in `policy/tools.rs`.
- `grep --context 3 foo src` would then ask in Home and with an Any rule, where it is Allow today; under Full Access it would still run. That is worth showing Pedro first.

## Unsure of
- GNU `grep`, `ggrep` and `rgrep` aren't on this Mac. Their reading of `--context NUM` is from the issue, not tried.
- The reviewer's `~/.config/*` lines are tested as `.config/gh*`. In the test world `.config/*` is a hard deny for any `grep`, recursive or not, so it can't show the difference. `grep --context 3 -- --flag *` in `~` was measured too: Ask outside Full Access, Allow under it. It isn't in a test.
