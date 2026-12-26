# issue109-nested-env handoff

Branch `agent/opus/issue109-nested-env`, issue 109. No contract change. Updated after review round 1.

## For Pedro: ordinary lines that newly ask (D-013)
Under Full Access these go from Allow to an Ask that can't be remembered. In the other presets they asked before too.

| Row | Kind of line | Example | Why |
| --- | --- | --- | --- |
| 1 | A `${NAME}` that is the command, or the start of its path, in an `env -S` text | `env -S '${EDITOR} x.txt'`, `env -S '${VIRTUAL_ENV}/bin/python x.py'`, `env -S '${SHELL} x.sh'`, `env -S 'nohup ${X} id'` | The value may be any command, or an option of `env` such as `-S…` |
| 2 | `${HOME}/…` or `${PWD}/…` as the command, when the line sets that variable or may do so, or behind `-i`, `--ignore-environment` or a lone `-` | `HOME=/x env -S '${HOME}/bin/tool x'`, `env -i -S '${HOME}/bin/tool x'` | The folder isn't known any more |
| 3 | A `${NAME}` that a second `-S` splits again | `env -S '-S "A=${X} make"'`, `env -S '-S "timeout ${T} make"'`, `env -S '-S "/opt/${V}/bin/node x.js"'` | Its value may hold more words |
| 4 | A wrapper's `${NAME}`, when the command would be another word without it, and the words look dangerous | `env -S 'timeout ${T} 5 git status'`, `env -S 'xargs -I ${R} git status'`, `env -S 'nice ${N} git status'` | An empty value moves the command |
| 5 | Two option values of `env` that are only variables | `env -S '-u ${A} -u ${B} node x.js'` | One may be set and the other empty |
| 6 | An option that no build of `env` knows, and a variable | `env -Z -S 'node ${X}'` | Any later word may be the command |
| 7 | More than 4 wrapper options that may or may not take a value, in a pipe to `make`, `at`, `batch`, `chroot` or `script` | `curl x \| xargs -i -i -i -i -i make` | The reading stops at 4. Before `git status` such a line asked already |
| 8 | More than 12 wrappers that can each be read in more than one way | 13 `script f` before `git status` | The reading stops at 12. Plain wrappers have no limit |
| 9 | A very long line with `env -S` | `env -S 'node --flag'` and about 580 to 860 file names; `env -S 'bash -c "…"'` with more than about 430 short commands; a text of more than about 20 KB | The second reading gets at most half of the budget that is left. From about 870 names it asked already |

**Still to decide: row 1.** The choice is one constant, `UNKNOWN_COMMAND_ASKS` in `dev/shell.rs`.
- With `false`, I measured Allow under Full Access for the lines of row 1, for `${CMD} id` and `timeout ${T} 5 ${CMD}`, and also for `-u ${A} -u ${B} x.js` and for row 2 (`SHELL=sudo … ${SHELL} id` included).
- A variable in the middle of the name still asks. `s${NOPE}udo id` and `${NOPE} sudo id` stay denied either way.
- Four gate tests have rows that expect the Ask and would change with it.
- One point against `false`: such a value may also be an option of `env` (`-Ssudo id`), which is more than the shell's own `$EDITOR` can do.

These stay Allow: `env -S 'node ${SCRIPT}'`, `env -S '${HOME}/bin/tool x'`, `env -S 'PATH=${PATH}:/x node' x.js`, `env -S '-u ${NAME} node' x.js`, `env -S '-u ${NAME} git commit -m ${MSG}'`, `env -S 'timeout ${T} git status'`, `env -S 'nice -n ${N} git status'`, `env -S 'xargs -n ${N} git status'`, `env -S '/opt/${V}/bin/node x.js'`, 20 `nice` before `git status`, and `env -S "$CMD"`, where the shell replaces the variable (D-P003).

I found no ordinary line that is newly denied.

## The idea
`dev`'s own reading runs first and is unchanged. Then each line where `env` has a `-S`, a `--` or a word like `a.b=1` is read once more (`check_env_texts` in `dev/mod.rs`). In this second reading every `-S` text is replaced by the words `env` splits it into, at any depth. What is left is the command as if it were written without `-S`, and the same rules check it.

- `read_env_argv`, `read_env_options` and `split_env_text` in `dev/shell.rs` do this. There is no list of forms and no limit on the depth.
- It only adds denies and asks, so no verdict gets weaker.
- A text with a variable that Atrium doesn't know is read twice: with the variable as written, and without it (it may be empty).
- The second reading has a budget of its own. When that ends, the line asks, and the reserve's new last step does the same reading on what its other steps left.

**Early ends that left no trace** are now noted (rows 7 and 8). The words left then decide whether the line asks, as for other unread wrappers. `unknown_tok_dangerous` now counts, behind a pipe, every command that runs what the pipe holds (`shell::STDIN_SCRIPTS`).

**`tar -cf/dev/sda x`** was denied without `env`, but not in `env -S`: the exact model (P2) knows nothing of words that `env` splits. `any_flag_value_device` now finds attached values in them with P2's own option lists.

## Review round 1
I reproduced every finding with the real gate before changing anything.

| Finding | Result |
| --- | --- |
| The row of 13 `command` (coordinator) | Fixed. Only wrappers that can be read in more than one way count towards the 12. 13, 40 and 300 plain wrappers before a blocked command are denied, and `echo ok` behind 13 keeps `dev`'s verdict |
| 1, a backslash before `${X}` | Fixed as proposed. The same for a name made of another variable |
| 2, reading past the command | Fixed. Only a wrapper's own options and operands are passed, and `find` never is |
| 3, options after `-` and assignments | Fixed for assignments. **For a lone `-` I rejected the proposed change** (below) |
| 4, `${HOME}`, `${PWD}`, `${SHELL}` | Fixed with the narrow rule: a folder is known only at the start of a path, never behind `-i`, never when the line may set it, and names count whole. `${SHELL}` holds a program, not a folder, so it is never known |
| 5, variables behind the command | Fixed: words at or behind the command are kept |
| 6, one variable set and one empty | Fixed: doubt starts at the second such word, and every later word may then be the command |
| 7, a user's Deny rule lost | Fixed in `dev/mod.rs`: the second reading gets at most half of what is left, and never what handing the paths to the user's rules needs. Tested with a real Deny rule and 400 to 770 file names. From about 780 names on that test's line, `dev`'s own reading ends the budget |
| 8, two test gaps | Both fixed (see Tests) |
| 9, the table and a function's name | Both fixed |

**The rejected part of finding 3.** The review says that options end at a lone `-` in every build. On macOS they don't. I ran these on this Mac, with a harmless `echo`:

| Line | `/usr/bin/env` |
| --- | --- |
| `env - -S 'echo one two'` | prints `one two` |
| `env - -S '-S "echo three  four"'` | prints `three four` |
| `env - - -i echo seven` | prints `seven` |
| `env A=1 -S 'echo five'`, `env - A=1 -S 'echo six'` | `-S: No such file or directory` |
| `env -- - echo eight` | `-: No such file or directory` |

With the proposed `ended = true`, `env - -S '-S "rm -rf /"'` became Allow under Full Access, and `the_text_is_found_wherever_it_stands` failed. So behind a lone `-` both builds count: options are still read, `--x=y` is an assignment as in GNU, and a short option with a `=` in it leaves the rest in doubt. The review's own cases are all denied.

**The 53 lines with `-u ${NAME}`** now pass, and the cases of finding 6 stay denied. What this accepts: with `NAME` empty, the next word is the option's value, and the first *variable* among the arguments could be the command. That is the D-P003 kind of doubt. Literal words are still read: `env -S '-u ${NAME} echo ${X} sudo id'` is denied.

**Weaker than round 0, but not than `dev`:** `env -S 'A=1 -S"rm -rf /"'` and `env A=1 -S 's${X}udo id'` are Allow under Full Access again. No build reads `-S` after an assignment; `env` looks for a program of that name and fails.

**Another older test changed:** two rows of `fix3_finding2_unbounded_wrappers_and_interpreters` in `tests/adversarial_m1_18.rs` (`cat .ssh/id_rsa` and `cat .npmrc` in a `-S` text behind 13 unknown options) now expect the credential-read Deny in all four settings, not an Ask. The same line without `-S` was measured for `.ssh/id_rsa` and is denied too.

## How a text is read
Sources: GNU coreutils `src/env.c` (`parse_split_string`, `build_argv`, `main`), and FreeBSD's `usr.bin/env/envopts.c` with Apple's copy in `shell_cmds/env`. "Run" means that I also ran it on this Mac with `printf` or `echo`. No GNU `env` is installed here, so GNU's side is read from source only.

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

After each `-S`, `env` reads its words again, so a text may start with options. The first assignment ends the options in every build. A lone `-` ends them in GNU only. Then come more words with a `=` (whatever stands before it), and the command.

## Variants of point 6
Measured with the real gate against the base commit. "New" means Allow under Full Access and Ask in the other four presets before, and Deny in all five now, with the inner command's reason. The inner text is `-S "rm -rf /"`.

| Variant | Result |
| --- | --- |
| `-iS`, `-viS`, `-iS'…'`, `-S` with `-vS` inside | New |
| `--split-string X`, `--split-string=X`, `--split=X`, `--s X`, `--sp` inside | New |
| after `-u NAME`, `-uNAME`, `-P PATH`, `-a x`, `-L me`, `-` | New |
| after `A=1` | Not an option there in any build; as on `dev` |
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

**Comparison with `dev`** (at `055cd36d`), in Full Access and Home: 9,920 generated lines (20 prefixes, 31 forms of `env`, 16 commands) and about 210 written by hand. None is weaker.

| Preset | Allow to Ask | Allow to Deny | Ask to Deny |
| --- | --- | --- | --- |
| Full Access | 1,325 | 705 | 23 |
| Home | 0 | 0 | 728 |

The generated lines are built to be hard, so these counts say nothing about how often a real line asks.

## Cost
- Each text is charged before it is split, and splitting is linear. A text inside another one is shorter than it. For `n` texts nested with quotes the line needs about `2^n` bytes, so a line is read a few times at most. Glued ones (`-S-S-S…`) are read in one go (`glued_splits`).
- A row of wrappers is read with one cursor, so its cost grows with the line (tested with 400 and 800).
- The second reading starts only after `dev`'s own has recorded its hits, so it can't take their budget. What it spends is charged to the call.
- In units, for one `env -S` line with 500 words or 5,000 blanks (a call has 16,777,216). Measured in round 0, not again:

| Line | `dev`'s reading | New reading, each time |
| --- | --- | --- |
| nested, plain words | 4,371,020 | 799,406 |
| one text, quoted words | 1,284,706 | 815,998 |
| nested, 500 `nice` | 10,612,257 | 933,844 |
| one quoted word of 10,000 bytes | 7,712,282 | 4,707,464 |

## Tests, and the change that makes each fail
I made each change, saw the test fail, and put the code back. Changes marked (0) are from round 0 and were not tried again.

In `tests/issue109_nested_env.rs` (real gate, every preset, Full Access asked directly):

| Test | Change |
| --- | --- |
| `every_rule_holds_behind_nested_texts`, `the_forms_of_the_issue_are_denied`, `the_text_is_found_wherever_it_stands` | (0) `check_command_noting_cd` never calls `check_env_texts`; or `any_flag_value_device` without its new part. The first also when the 7th step of `check_in_steps` reads as before; the last also when a lone `-` ends the options |
| `the_text_is_read_as_env_reads_it` | (0) no arm for `\_` in `split_env_text`; or no `EnvRead::Unset` in `check_env_texts` |
| `an_unknown_variable_that_may_be_the_command_asks` | (0) `read_env_argv` doesn't note `opaque` |
| `a_reading_that_ends_early_asks` | (0) `break` at once for `left == 0` in `unwrap_reading_steps`; or no `STDIN_SCRIPTS` in `unknown_tok_dangerous` |
| `a_long_row_of_wrappers_hides_nothing` | every wrapper counts towards the 12 |
| `a_value_split_again_is_seen_behind_a_backslash` | no arm for a `\` before a variable in `split_env_text` |
| `a_wrapper_ends_at_the_command_it_runs` | the reading goes on past the command |
| `an_assignment_ends_the_options` | an assignment ends nothing; or `dashed` is never set |
| `a_known_folder_is_known_only_where_a_path_starts` | `-i` keeps the folders; built names are ignored; names match in part; or a folder is known anywhere in a word |
| `a_variable_of_a_wrapper_may_move_the_command` | no `Unset` reading for wrappers; moved words aren't noted; or no exemption for a word that is no number |
| `two_variables_before_the_command_are_read_apart` | no doubt at the second word; doubt at the first; or the `Unset` reading asks too (the 53 lines) |
| `a_deny_rule_is_never_lost_to_the_second_reading` | the second reading may take all that is left |
| `ordinary_lines_keep_their_verdict` | (0) `\` and a blank (or `\t`) ends a word in `split_env_text` |
| `a_denied_line_stays_denied_when_the_budget_ends` | the 7th step of `check_in_steps` reads as before |

In `dev/tests.rs`:

| Test | Change |
| --- | --- |
| `i109_a_text_is_split_as_env_splits_it` | a folder is known anywhere in a word; (0) no arm for `\_`, or `\` and a blank ends a word |
| `i109_the_split_words_take_the_place_of_the_text` | the reading goes on past the command |
| `i109_the_reserve_reads_nested_texts_too` | the 7th step of `check_in_steps` reads as before |
| `i109_the_cost_grows_with_the_line` | (0) `glued_splits` reads nothing |
| `i109_the_new_reading_never_takes_the_budget_of_a_hit` | (0) `check_env_texts` runs before `check_as_before` |
| `i109_a_long_row_of_wrappers_is_read_through`, `i109_a_reading_that_ends_early_is_noted` | every wrapper counts towards the 12 |

**An older test changed.** `i48_steps_are_noted_only_when_one_is_left_out` asks the gate about 64 and 65 `env` before `git status`: Allow, then Ask, under Full Access. It still checks the lexer on the line with texts. It fails when `Steps::left_out` is never set, and when every wrapper counts.

## To verify
```fish
cd ../atrium-wt/issue109-nested-env
cargo test --locked -p atrium-core --test issue109_nested_env
cargo test --locked -p atrium-core --lib evaluate::dev
cargo test --locked -p atrium-core --lib lex
cargo clippy --locked -p atrium-core --lib --tests
```

At `c0b243b4` these passed: 16, 50 and 41 tests, and clippy and `cargo fmt --check` were clean. I didn't run the full suite or Linux.

## Not covered, and doubts
- **A user's own Deny rules don't see a nested command.** `env -S '-S "npm publish"'` with a Deny rule for `npm publish` is still not matched: those rules use P1's units (`lex/best_effort.rs`), which I didn't change. I read this from the code and did not test it with a rule. The brief is about the always-blocked rules, but this deserves an issue.
- **A very large set of user rules** that needs more than half of what is left, and more than the reserve, could still end in an Ask on a long `env -S` line. I haven't built such a case.
- **Some lines with one variable set and one empty ask instead of being denied**: `env -S '-u ${N} s${X}udo id'` and `env -S 'xargs -I ${T} s${X}udo id'`.
- **`env -S 'find . -exec env -S "A=${X} make" \;'`** is judged as if the inner `env` got the value whole, like the shell's `$X`.
- **The same gaps exist without `env -S`**, and are unchanged: `$'sudo' id` (and so `env -S $'sudo id'`), `{sudo,id}` (and `env {-S,'sudo id'}`), `parallel`, `watch` and `ssh h` before a command, `eval 'tar -cf/dev/sda x'`, `env -i tar -cf/dev/sda x`, `env A=1 tar -cf/dev/sda x`, and `X=sudo; $X id` (D-P003). All are Allow under Full Access.
- **`env "$(echo -S)" 'sudo id'` and `env "$(echo -i)" sudo id`** are Allow under Full Access: an option of `env` that comes from a substitution isn't read. Unchanged, but closer to this issue than the others.
- **Homebrew's `genv`** is not known as `env`.
- `rm -rf ${BUILD}/foo` in an `env -S` text is judged like `rm -rf $BUILD/foo` in the shell.
- uutils' `env` may know `${NAME:default}`. That is from memory. Such a variable counts as unknown, so it asks.
- GNU's behaviour was never run, only read.
