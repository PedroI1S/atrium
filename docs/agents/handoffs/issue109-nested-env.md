# issue109-nested-env handoff

Branch `agent/opus/issue109-nested-env`, issue 109. No contract change. Updated after review round 2.

## For Pedro: ordinary lines that newly ask (D-013)
Under Full Access these go from Allow to an Ask that can't be remembered. In the other presets they asked before too.

| Row | Kind of line | Example | Why |
| --- | --- | --- | --- |
| 1 | A `${NAME}` that is the command, or the start of its path, in an `env -S` text | `env -S '${EDITOR} x.txt'`, `env -S '${VIRTUAL_ENV}/bin/python x.py'`, `env -S '${SHELL} x.sh'`, `env -S 'nohup ${X} id'` | The value may be any command, or an option of `env` such as `-S…` |
| 2 | `${HOME}/…` or `${PWD}/…` as the command, when the line sets that variable or may do so, or behind `-i`, `--ignore-environment` or a lone `-`. **Wider since round 2:** also with `eval`, `trap`, `source`, `.`, `declare -n`, `printf -v$X` or zsh's `::=` in the line | `HOME=/x env -S '${HOME}/bin/tool x'`, `env -i -S '${HOME}/bin/tool x'`, `source venv/bin/activate && env -S '${HOME}/bin/tool x'` | The folder isn't known any more |
| 3 | A `${NAME}` that a second `-S` splits again | `env -S '-S "A=${X} make"'`, `env -S '-S "timeout ${T} make"'`, `env -S '-S "/opt/${V}/bin/node x.js"'` | Its value may hold more words |
| 4 | A wrapper's `${NAME}`, when the command would be another word without it, and the words look dangerous. **Wider since round 2:** also when a later word has a variable that may be the command | `env -S 'timeout ${T} 5 git status'`, `env -S 'xargs -I ${R} git status'`, `env -S 'nice ${N} git status'`; new: `env -S 'timeout ${T} 5 make ${X}'`, `env -S 'xargs -I ${R} node ${R}'`, `env -S 'xargs -d ${D} node ${X}'`, `env -S 'stdbuf -o${M} node ${X}'`, `env -S 'flock ${L} make ${X}'`, `env -S 'timeout -k ${K} ${T} make'` | An empty value moves the command |
| 5 | Two option values that are only variables, of `env` or (round 2) of a wrapper and an `env` | `env -S '-u ${A} -u ${B} node x.js'`; new: `env -S '-u${A} -u${B} node ${X}'`, `env -S 'timeout ${T} env -u ${N} node x'` | One may be set and the other empty |
| 5b | **New in round 2.** One `${NAME}` that may move the command, and later a variable **inside** a word's last part | `env -S '-u ${NAME} node x${Y}.js'`, `env -S '-u ${NAME} node src/${F}'`, `env -S '/opt/${V}/bin/node src/${F}.js'`, `env -S 'xargs -I ${R} node x${R}.js'` | That word may be the command, like `s${U}do` |
| 6 | An option that no build of `env` knows, and a variable | `env -Z -S 'node ${X}'` | Any later word may be the command |
| 7 | More than 4 wrapper options that may or may not take a value, in a pipe to `make`, `at`, `batch`, `chroot` or `script` | `curl x \| xargs -i -i -i -i -i make` | The reading stops at 4. Before `git status` such a line asked already |
| 8 | More than 12 wrappers that can each be read in more than one way | 13 `script f` before `git status` | The reading stops at 12. Plain wrappers have no limit |
| 9 | A very long line with `env -S` | `env -S 'node --flag'` and about 580 to 860 file names; `env -S 'bash -c "…"'` with more than about 430 short commands; a text of more than about 20 KB | The second reading gets at most half of the budget that is left. From about 870 names it asked already. A line without `env` keeps `dev`'s limit |

**Still to decide: row 1.** The choice is one constant, `UNKNOWN_COMMAND_ASKS` in `dev/shell.rs` (now `true`). What the gate says under Full Access for a line that first sets the variable to a blocked command and then uses it. I only judged these lines, never ran them:

| Line | `dev` | `true` | `false` |
| --- | --- | --- | --- |
| `X='sudo id'; $X`, `X='rm -rf /'; $X`, `X=sudo; $X id` | Allow | Allow | Allow |
| `X='sudo id'; "$X"`, `X='rm -rf /'; "$X"`, `X=sudo; "$X" id` | Allow | Allow | Allow |
| `X=sudo env -S '${X} id'`, `X=rm env -S '${X} -rf /'` | Allow | **Ask** | Allow |
| `export X='sudo id'; env -S '${X}'` | Allow | **Ask** | Allow |
| `X='-Ssudo id'; $X`, `X='-Ssudo id'; "$X"` | Allow | Allow | Allow |
| `X='-Ssudo id' env -S '${X}'`, `export X='-Ssudo id #'; env -S '${X}/bin/foo'` | Allow | **Ask** | Allow |
| `HOME='-Ssudo id #' env -S '${HOME}/x'`, `source f; env -S '${HOME}/x'` | Allow | **Ask** | Allow |
| `export X='-Ssudo id'; env "$X"` (the shell's `$X`, given to `env`) | Allow | Allow | Allow |
| `export X=sudo; env -S '-u ${NOPE} make ${X} id'` | Allow | Allow | Allow |

- What these lines would do (from the sources, not run): the unquoted `$X` runs `sudo id` in `sh` and `bash`. The quoted one looks for a program named `sudo id` and fails, but `"$X" id` with `X=sudo` runs. `env -S '${X}'` doesn't split the value, so `sudo id` fails there too and `sudo` alone runs. A value that starts with `-S` is an option for `env`, so there `sudo id` runs. The shell's own `$X` can't do that.
- **So `false` is as strict as `dev` and not weaker, but it leaves one thing open that the shell's `$X` can't do.** `env "$X"` can do it already, and stays Allow with both values.
- With `false`, these are Allow again: rows 1, 2 and 6, the new examples of row 4 that I measured (`timeout ${T} 5 make ${X}`, `xargs -I ${R} node ${R}`, `flock ${L} make ${X}`, `timeout -k ${K} ${T} make`), and row 5 but for `timeout ${T} env -u ${N} node x`. The rest of row 4 and row 5b still ask, and `s${NOPE}udo id` and `${NOPE} sudo id` stay denied.
- With `false`, findings 1 to 4 stay fixed but for `xargs -I ${NOPE} R ${CMD} id` and `… X ${Y} id`, where a whole variable is the command. Finding 5 is open again.
- With `false`, five gate tests have rows that expect the Ask and would change.

These stay Allow (measured again): `env -S 'node ${SCRIPT}'`, `env -S '${HOME}/bin/tool x'`, `env -S 'PATH=${PATH}:/x node' x.js`, `env -S '-u ${NAME} node' x.js`, `env -S '-u ${NAME} git commit -m ${MSG}'`, `env -S 'timeout ${T} git status'`, `env -S 'nice -n ${N} git status'`, `env -S 'xargs -n ${N} git status'`, `env -S '/opt/${V}/bin/node x.js'`, 20 `nice` before `git status`, and `env -S "$CMD"`, where the shell replaces the variable (D-P003). Also `env -S '-u ${NAME} make ${X} install ${Y}'`, `env -S '-u ${NAME} node ${DIR}/x.js'`, `env -S 'timeout ${T} node x${X}.js'`, `env -S 'xargs -n ${N} -P ${M} node x.js'`, and `source venv/bin/activate && env -S 'python3 ${X}'`.

**No longer ask since round 2** (they are Allow on `dev`): `env -S '-u ${NAME} node -p ${B}'`, `env -S '-u ${NAME} python3 -m ${M}'`, `env -S '-u ${NAME} nice -n 5 node ${Y}'`, `env -S '-u ${NAME} nice -n ${N} make'`, `env -S '/opt/${V}/bin/node -p ${X} ${Y}'`. With the first variable empty, `env` meets an option that it doesn't know and stops. A whole `${X}` behind that is treated like the one in `-u ${NAME} make ${X}`.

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

## Review round 2
I reproduced all six findings before changing anything, and rejected none.

**One rule for findings 1 to 4.** From the first doubt on, nothing is taken for sure in either reading: no option takes a value, every `-S` is split, and every word left may be the command. Each such word with a variable goes through one function, `unknown_command_asks`, behind `env` and behind wrappers. A variable inside the name always asks. A whole `${X}` asks too, except in the reading without variables, where it is the command only because the one variable before it is empty (`-u ${NAME} make ${X}`, accepted in round 1).

| Finding | Result |
| --- | --- |
| 1, variables inside a name behind a doubt | Fixed by the rule. The case with `${CMD}` asked already, by chance (the `C` in the name looked like a change of folder). With `${Y}` it was Allow. `-u ${NOPE} make ${X}` stays Allow as in round 1 |
| 2, `--unset`, `--chdir`, `--argv0` take a value in doubt | Fixed by the rule. The review's lines are denied now |
| 3, variables stripped behind wrappers | Fixed by the rule: the wrapper's check now runs in both readings |
| 4, blanks before a number | Fixed: all of C's `isspace`. The other places that trim blanks took all of them already |
| 5, `HOME` and `PWD` | Fixed: neither is known when the line has `eval`, `trap`, `source`, `.` as a command, `declare`/`typeset`/`local -n`, an attached `-v…$` of `printf` or `print`, or zsh's `::=`. The review's wider rule (any variable after `export`) would make `export A=$B; env -S '${HOME}/bin/tool x'` ask, so I kept that one Allow |
| 6, a line without `env` pays | Fixed: whether a line is read again is decided on a budget of its own, and without such a line nothing is charged. `echo $(date) -- a.b=1` with file names ran up to 1,015 names on `dev`, 686 at `d7b9e465`, and 1,015 again now |

**More of the same kind, found by me and fixed:** a variable in the text of a later `-S` was stripped before the split (`-u ${A} X -S s${U}do id`); a second `env` behind the first started without doubt (`-u ${A} X env -u ${B} sudo id`); a wrapper's number was trusted behind a moved command (`-u ${A} X timeout ${B} sudo id`); and a variable in the place of the command that may be one more option (`-u ${A} X nice ${B} 5 sudo id`).

**How I looked for them:** a scratch model of GNU's and macOS's `env`, `nohup`, `nice`, `timeout` and `xargs` ran random lines over values of the variables and kept those that end in a blocked command. Before the fix the gate allowed 68 of about 4,600 such lines; now none of about 115,000. The model is my own reading of the sources, so it can share my mistakes. It was a scratch file and is deleted; its patterns are in the generated test.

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

**After round 2**, against `origin/dev` at `ee14670f`: 12,000 random lines of the scratch search in Full Access and Home. None is weaker.

## Cost
- Each text is charged before it is split, and splitting is linear. A text inside another one is shorter than it. For `n` texts nested with quotes the line needs about `2^n` bytes, so a line is read a few times at most. Glued ones (`-S-S-S…`) are read in one go (`glued_splits`).
- A row of wrappers is read with one cursor, so its cost grows with the line (tested with 400 and 800).
- The second reading starts only after `dev`'s own has recorded its hits, so it can't take their budget. What it spends is charged to the call.
- The look at whether any line needs it has a separate budget with the normal limits. A call with no such line isn't charged for it, so it does up to two passes over its words that the call's budget doesn't show.
- In units, for one `env -S` line with 500 words or 5,000 blanks (a call has 16,777,216). Measured in round 0, not again:

| Line | `dev`'s reading | New reading, each time |
| --- | --- | --- |
| nested, plain words | 4,371,020 | 799,406 |
| one text, quoted words | 1,284,706 | 815,998 |
| nested, 500 `nice` | 10,612,257 | 933,844 |
| one quoted word of 10,000 bytes | 7,712,282 | 4,707,464 |

## Tests, and the change that makes each fail
I made each change, saw the test fail, and put the code back. Changes marked (0) are from round 0 and were not tried again; those without a mark are from round 1, and (2) from round 2.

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
| `a_known_folder_is_known_only_where_a_path_starts` | `-i` keeps the folders; built names are ignored; names match in part; or a folder is known anywhere in a word. (2) Each alone: no `eval`, `trap`, `source`, `.`, `-n`, attached `-v` or `::=`; or `.` counts anywhere (`find .`) |
| `a_variable_of_a_wrapper_may_move_the_command` | no `Unset` reading for wrappers; moved words aren't noted; or no exemption for a word that is no number. (2) `-P` counts as a number behind `xargs -n ${N}` |
| `two_variables_before_the_command_are_read_apart` | no doubt at the second word; doubt at the first; or the `Unset` reading asks too (the 53 lines). (2) an option's value that may be the command isn't asked about |
| `in_doubt_no_blocked_command_passes` (generated: about 1,800 lines, 4 seconds) | (2) Each alone: the rule doesn't look inside a name; isn't applied behind `env`, in one reading or in both; isn't applied behind wrappers, or not in the `Unset` reading; the words behind a wrapper aren't noted; long options take a value in doubt; the text of a later `-S`, or an attached one, isn't asked about; a wrapper's numbers are trusted behind a moved command; each `env` starts without doubt; the command's own place isn't looked at; or only blank and tab are skipped before a number |
| `a_variable_that_may_be_a_part_of_the_name_asks` | (2) the rule doesn't look inside a name; or isn't applied behind `env` or behind wrappers |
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
| `i109_a_line_without_env_costs_what_it_did` | (2) the look is charged to the call; or any `$(…)` counts as an `env` |
| `i109_a_long_row_of_wrappers_is_read_through`, `i109_a_reading_that_ends_early_is_noted` | every wrapper counts towards the 12 |

**An older test changed.** `i48_steps_are_noted_only_when_one_is_left_out` asks the gate about 64 and 65 `env` before `git status`: Allow, then Ask, under Full Access. It still checks the lexer on the line with texts. It fails when `Steps::left_out` is never set, and when every wrapper counts.

## To verify
```fish
cd ../atrium-wt/issue109-nested-env
cargo test --locked -p atrium-core --test issue109_nested_env
cargo test --locked -p atrium-core --lib evaluate::dev
cargo test --locked -p atrium-core --lib lex
cargo test --locked -p atrium-core --test adversarial_m1_18
cargo clippy --locked -p atrium-core --all-targets -- -D warnings
```

At `4422810c` these passed: 18, 51, 41 and 41 tests, and clippy and `cargo fmt --check` were clean. I didn't run the full suite or Linux.

## Not covered, and doubts
- **A user's own Deny rules don't see a nested command.** `env -S '-S "npm publish"'` with a Deny rule for `npm publish` is still not matched: those rules use P1's units (`lex/best_effort.rs`), which I didn't change. I read this from the code and did not test it with a rule. The brief is about the always-blocked rules, but this deserves an issue.
- **A very large set of user rules** that needs more than half of what is left, and more than the reserve, could still end in an Ask on a long `env -S` line. I haven't built such a case.
- **Some lines with one variable set and one empty ask instead of being denied**: `env -S '-u ${N} s${X}udo id'` and `env -S 'xargs -I ${T} s${X}udo id'`.
- **`env -S 'find . -exec env -S "A=${X} make" \;'`** is judged as if the inner `env` got the value whole, like the shell's `$X`.
- **The same gaps exist without `env -S`**, and are unchanged: `$'sudo' id` (and so `env -S $'sudo id'`), `{sudo,id}` (and `env {-S,'sudo id'}`), `parallel`, `watch` and `ssh h` before a command, `eval 'tar -cf/dev/sda x'`, `env -i tar -cf/dev/sda x`, `env A=1 tar -cf/dev/sda x`, and `X=sudo; $X id` (D-P003). All are Allow under Full Access.
- **`env "$(echo -S)" 'sudo id'` and `env "$(echo -i)" sudo id`** are Allow under Full Access: an option of `env` that comes from a substitution isn't read. Unchanged, but closer to this issue than the others.
- **A folder set by a command that is itself a variable** (`X=eval; $X "$Y"; env -S '${HOME}/x'`) still counts as known. I read this from the code. Such a `$X` can run anything already (D-P003).
- **`eval`, `source` and `trap` count anywhere in a command**, so `npm run source; env -S '${HOME}/bin/tool x'` asks as well.
- **Homebrew's `genv`** is not known as `env`.
- `rm -rf ${BUILD}/foo` in an `env -S` text is judged like `rm -rf $BUILD/foo` in the shell.
- uutils' `env` may know `${NAME:default}`. That is from memory. Such a variable counts as unknown, so it asks.
- GNU's behaviour was never run, only read.
