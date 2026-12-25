# issue109-nested-env handoff

Branch `agent/opus/issue109-nested-env`, issue 109. No contract change.

## For Pedro: ordinary lines that newly ask (D-013)
All of these go from Allow to an Ask that can't be remembered under Full Access. In the other presets they asked before too (measured without any rule).

| Kind of line | Example | Why |
| --- | --- | --- |
| A `${NAME}` that is the command, or its folder's start, in an `env -S` text | `env -S '${EDITOR} x.txt'`, `env -S '${VIRTUAL_ENV}/bin/python x.py'` | The value may be any command, or `-S…` |
| The same with `${HOME}`, `${PWD}` or `${SHELL}`, when the line names that variable in another way too | `HOME=/x env -S '${HOME}/bin/tool x'` | The line may have changed it |
| A `${NAME}` that a second `-S` splits, or before the command of a wrapper in such a text | `env -S '-S "timeout ${T} make"'` | Its value may hold more words |
| More than 12 wrappers, one behind the other, before a word that may be dangerous | 20 `nice` before `git status` | The reading stops at 12 |
| A very long line with `env -S` | `env -S 'node --flag'` and 700 to 800 file names; a script of 25 to 30 KB in the text | The second reading spends what is left of the budget. Such lines asked from about 850 names, or 32 KB, already |

These stay Allow: `env -S 'node ${SCRIPT}'`, `env -S '${HOME}/bin/tool x'`, `env -S 'PATH=${PATH}:/x node' x.js`, `env -S '-u ${NAME} node' x.js`, `env -S 'timeout ${T} make'`, `env -S '/opt/${V}/bin/node x.js'`, and `env -S "$CMD"`, where the shell replaces the variable (D-P003).

I found no ordinary line that is newly denied.

## The idea
`dev`'s own reading runs first and is unchanged. Then each line where `env` has a `-S`, a `--` or a word like `a.b=1` is read once more (`check_env_texts` in `dev/mod.rs`). In this second reading every `-S` text is replaced by the words `env` splits it into, at any depth. What is left is the command as if it were written without `-S`, and the same rules check it.

- `read_env_argv`, `read_env_options` and `split_env_text` in `dev/shell.rs` do this. There is no list of forms and no limit on the depth.
- It only adds denies and asks, so no verdict gets weaker.
- A text with a variable that Atrium doesn't know is read twice: with the variable as written, and without it (it may be empty).
- When the budget is spent, the reserve's new last step does the same on what its other steps left.

**Early ends that left no trace:**
- More than 12 wrappers, and more than 4 options with two readings when another wrapper has an unknown option, are now noted. The words left then decide whether the line asks, as for other unread wrappers.
- `unknown_tok_dangerous` now counts, behind a pipe, every command that runs what the pipe holds (`shell::STDIN_SCRIPTS`: `make`, `at`, `batch`, `chroot`, `script`).

**`tar -cf/dev/sda x`** was denied without `env`, but not in `env -S`: the exact model (P2) knows nothing of words that `env` splits. `any_flag_value_device` now finds attached values in them with P2's own option lists.

## How a text is read
Sources: GNU coreutils `src/env.c` (`parse_split_string`, `build_argv`, `main`), and FreeBSD's `usr.bin/env/envopts.c` with Apple's copy in `shell_cmds/env`. "Run" means that I also ran it on this Mac with `printf`. No GNU `env` is installed here, so GNU's side is read from source only.

| In the text | Read as | macOS | GNU |
| --- | --- | --- | --- |
| blank, tab, newline, `\v \f \r` characters | ends a word | run | same |
| `'…'` | all kept but `\'` and `\\` | source | same |
| `"…"` | blanks kept, escapes read | run | same |
| `\_` | ends a word; a blank inside `"…"` | run | same |
| `\t \n \r \f \v` | that character, in the word | source | same |
| `\c`; `#` where a word starts | ends the text | run | same |
| `\#`, `\$`, `\"`, `\'`, `\\` | that character | run (`\#`) | same |
| `\` and a blank | the blank, in the word | run | refuses it |
| other escapes, a last `\`, an open quote | the `\` dropped, or read up to the end | refuses them (run for `\q`, last `\`) | refuses them |
| `${NAME}` | the value, not split again unless a later `-S` holds it | run | same |
| `$NAME`, `${NAME:-x}` | as written; an unknown variable | refuses them | refuses them |

After each `-S`, `env` reads its words again, so a text may start with options. Then come one `-`, every word with a `=` (whatever stands before it, also after `--`), and the command.

## Variants of point 6
Measured with the real gate against the base commit. "New" means Allow under Full Access and Ask in the other four presets before, and Deny in all five now, with the inner command's reason. The inner text is `-S "rm -rf /"`.

| Variant | Result |
| --- | --- |
| `-iS`, `-viS`, `-iS'…'`, `-S` with `-vS` inside | New |
| `--split-string X`, `--split-string=X`, `--split=X`, `--s X`, `--sp` inside | New |
| after `-u NAME`, `-uNAME`, `-P PATH`, `-a x`, `-L me`, `-`, `A=1` | New |
| after `-C DIR` | Deny; asked in every preset before, since the folder changes |
| after an option that no build knows (`-Z`, `-Z x`, `-ZS`, `--foo`) | New; any word may be the command |
| behind `nohup`, `xargs`, `script f`, `flock l`, `time`, `timeout`, `command`, `exec`, `busybox` | New |
| `sudo -u me env -S …` | Denied before (privilege-escalation) |
| in `script -c`, `flock -c`, `eval`, `sh -c`, `$(…)`, backticks, `find -exec` | New |
| empty text, then a nested one | New |
| `env -S '# x' rm -rf /`, `rm -rf / # x`, `rm -rf /\c x` | Denied before |
| a real newline or tab between the words | Denied before; New when nested |
| `\n` or `\t` in a nested text | New. In a single text (`'\trm -rf /'`) the tab is part of the name: stays Allow / Ask |
| a last `\` | Denied before, though both builds refuse it |
| `r${NOPE}m`, `${NOPE} rm`, `-u ${NOPE} X rm` | New |
| `${CMD} -rf /`, `-${X} "rm -rf /"` | Ask that can't be remembered, in every preset; Allow / Ask before |
| `rm\ -rf /` (one word) | Stays Allow / Ask |

The issue's forms are all denied in every preset with the right reason. `$(which env) -S '-S "x y"'` keeps its verdict: it now reads the harmless command `x`, not one named `"x`.

I compared 494 lines in all five presets with the base commit. None is weaker and none is denied for another reason. Under Full Access 125 went from Allow to Deny, 40 from Allow to Ask, 5 from an ordinary Ask to Deny, 2 from an exhausted Ask to Deny.

## Cost
- Each text is charged before it is split, and splitting is linear. A text inside another one is shorter than it. For `n` texts nested with quotes the line needs about `2^n` bytes, so a line is read a few times at most. Glued ones (`-S-S-S…`) are read in one go (`glued_splits`).
- The second reading starts only after `dev`'s own has recorded its hits, so it can't take their budget. User Deny rules run later, on a reserve that was there before.
- In units, for one `env -S` line with 500 words or 5,000 blanks (a call has 16,777,216):

| Line | `dev`'s reading | New reading, each time |
| --- | --- | --- |
| nested, plain words | 4,371,020 | 799,406 |
| one text, quoted words | 1,284,706 | 815,998 |
| nested, 500 `nice` | 10,612,257 | 933,844 |
| one quoted word of 10,000 bytes | 7,712,282 | 4,707,464 |

## Tests, and the change that makes each fail
I made each change, saw the test fail, and put the code back.

In `tests/issue109_nested_env.rs` (real gate, every preset):

| Test | Change |
| --- | --- |
| `every_rule_holds_behind_nested_texts`, `the_forms_of_the_issue_are_denied`, `the_text_is_found_wherever_it_stands` | `check_command_noting_cd` never calls `check_env_texts`; or `any_flag_value_device` without its new part (the `tar` and `sort` lines) |
| `the_text_is_read_as_env_reads_it` | no arm for `\_` in `split_env_text`; or no `EnvRead::Unset` in `check_env_texts` |
| `an_unknown_variable_that_may_be_the_command_asks` | `read_env_argv` doesn't note `opaque` |
| `a_reading_that_ends_early_asks` | `break` at once for `left == 0` in `unwrap_reading_steps`; or no `STDIN_SCRIPTS` in `unknown_tok_dangerous` |
| `ordinary_lines_keep_their_verdict` | `\` and a blank (or `\t`) ends a word in `split_env_text` |
| `a_denied_line_stays_denied_when_the_budget_ends` | **None found.** It passes with every change I tried; it only guards the verdict. The unit test on the budget below is the one that proves the rule |

In `dev/tests.rs`:

| Test | Change |
| --- | --- |
| `i109_a_text_is_split_as_env_splits_it` | no arm for `\_`, or `\` and a blank ends a word |
| `i109_the_split_words_take_the_place_of_the_text`, `i109_the_reserve_reads_nested_texts_too` | `read_env_argv` returns `None` always; the second also without the 7th step of `check_in_steps` |
| `i109_the_cost_grows_with_the_line` | `glued_splits` reads nothing |
| `i109_the_new_reading_never_takes_the_budget_of_a_hit` | `check_env_texts` runs before `check_as_before` |
| `i109_a_reading_that_ends_early_is_noted` | no note at 12 wrappers; or `choices_before.is_none() && choices > MAX_CHOICES` |

**An older test changed.** `i48_steps_are_noted_only_when_one_is_left_out` had a text with 13 wrappers, which is now noted for that reason. I moved one wrapper out of it, so the step counts (64 and 65) and what it checks about them are the same. Its line with 64 steps was Allow under Full Access and now asks, so the test expects Ask for both.

## To verify
```fish
cd ../atrium-wt/issue109-nested-env
cargo test --locked -p atrium-core --test issue109_nested_env
cargo test --locked -p atrium-core --lib evaluate::dev
cargo test --locked -p atrium-core --lib lex
cargo clippy --locked -p atrium-core --lib --tests
```

## Not covered, and doubts
- **A user's own Deny rules don't see a nested command.** `env -S '-S "npm publish"'` with a Deny rule for `npm publish` is still not matched: those rules use P1's units (`lex/best_effort.rs`), which I didn't change. I read this from the code and did not test it with a rule. The brief is about the always-blocked rules, but this deserves an issue.
- **13 or more wrappers before a nested `env -S`** give an Ask, not a Deny.
- **The same gaps exist without `env -S`**, and are unchanged: `$'sudo' id` (and so `env -S $'sudo id'`), `{sudo,id}` (and `env {-S,'sudo id'}`), `parallel`, `watch` and `ssh h` before a command, `eval 'tar -cf/dev/sda x'`, and `X=sudo; $X id` (D-P003). All are Allow under Full Access.
- **`env "$(echo -S)" 'sudo id'` and `env "$(echo -i)" sudo id`** are Allow under Full Access: an option of `env` that comes from a substitution isn't read. Unchanged, but closer to this issue than the others.
- **Homebrew's `genv`** is not known as `env`.
- `rm -rf ${BUILD}/foo` in an `env -S` text is judged like `rm -rf $BUILD/foo` in the shell.
- uutils' `env` may know `${NAME:default}`. That is from memory. Such a variable counts as unknown, so it asks.
- GNU's behaviour was never run, only read.
- I ran only the `evaluate::dev` and `lex` unit tests and the new file, not the full suite, and not Linux.
