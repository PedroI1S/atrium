# D-P011: every word of a search is checked for hard denies

**2026-12-15, decided by Pedro** under D-013, after Neon's seventh review of M2S1-06. It goes with D-P010.

**The case.** Atrium decides what each word of `rg`, `grep` or `git grep` is from its own tables of their options. When a table is wrong, a file the tool really reads is taken for a flag's value or the pattern and is never checked: `grep -e x --color sub/klink` read the key behind `sub/klink`, because the table said `--color` takes the next word, and GNU and BSD `grep` don't. These tools have hundreds of options across their builds, so reviews kept finding such entries one by one. D-P010 closed the same class for the cwd.

Pedro was shown the trade and chose to "add the rule and accept the false blocks", with Full Access letting through what isn't harmful.

- **Rule:** each word of a search that Atrium reads as no path (the pattern, a flag, a flag's value) is still checked for hard denies at the unit's cwd: the word itself (its glob's matches when it is unquoted), the value of a `--name=value`, and each tail of a short cluster (`-fFILE`). A hit blocks in every setting but Full Access. Nothing else about such a word counts.
- **Full Access:** a hit from this rule doesn't block there, and the search runs. Paths Atrium reads as paths stay hard denies in every setting.
- **Accepted cost:** a false block when a pattern names a protected file where the search runs: `grep -r .npmrc proj` from home, `rg -e sub/klink docs` where `sub/klink` leads to a key.
- **Not covered:** a word Atrium can't read at all (a variable, a substitution) is Unread already, and a unit at an unknown cwd too. Tools other than the searches keep their tables.
- **In the engine:** `ToolEffects::search_words`, set in `classify_search` and `git_grep`; `search_word_hits` in `paths/command.rs`, with filesystem caps of its own; hits are `HitSource::SearchWord`, which `decide_clear` skips under Full Access. Each word is checked once per cwd in a call, a relative word whose first name isn't in the cwd costs one `lstat`, and a tail's `~` is read from the cwd, as the shell leaves it (`--regexp=~/x`), so a line of many patterns stays linear (§8).
- **Tests changed with it:** three older tests pinned D-210's "a pattern is not a path" for a pattern naming `~/.npmrc` or a key where the search runs; they now want the hard deny outside Full Access (`round4_pattern_operands_are_not_paths`, `round5_hooks_are_per_unit_word_and_byte`, `r3_11_grep_patterns_are_not_peeled`); the new rule's own test is `dp011_a_searchs_words_are_checked_for_hard_denies`.
