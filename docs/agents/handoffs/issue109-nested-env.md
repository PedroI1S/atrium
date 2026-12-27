# issue109-nested-env handoff

Branch `agent/opus/issue109-nested-env`, issue 109. No contract change. Updated after review round 9. This version says what holds now; how each round got there is in git (`git log -- docs/agents/handoffs/issue109-nested-env.md`) and in the reviews.

## For Pedro: ordinary lines that newly ask (D-013)
Under Full Access these go from Allow to an Ask that can't be remembered. In the other presets they asked before too. A command that is itself a variable is no longer among them: it passes, as you decided in D-P019.

**How many:** 150 of 1,247 ordinary `env -S` lines that I made up (29 beginnings by 43 commands; without a beginning none asks). The beginnings are chosen for their variables, so this says nothing about how often a real line asks.

| Lines | Beginning | Before round 8 |
| --- | --- | --- |
| 71 | `flock` and a variable | 75 |
| 43 | `--unset NODE_OPTIONS`: each of its lines, by the new rule for row 9 | 0 |
| 21 | two variables for `xargs` | 21 |
| 9 | `-u ${NAME}` and one more variable | 10 |
| 6 | a second `-S` | 6 |

A second list of 552 lines puts a variable into the folder of a path (`rm -rf ${BUILD}/x`, `cat ${D}/README.md`) behind 12 beginnings. There 196 ask: nearly all of the lines with two variables before the command, with `flock ${L}`, `xargs -I ${R}` or `timeout ${T} 5`, and three with `-u ${NAME}` (row 6). None of them is new in round 8 or 9, but 36 were denied before round 8, and 26 of those ask now.

A third list, new in round 9, has 513 lines with a program in a variable's folder and its options (`${JAVA_HOME}/bin/java -Xmx${M} -jar x.jar`), behind 9 beginnings. There 223 ask: 114 behind `nohup` or `timeout`, 55 behind `-u`, 28 behind an assignment, and 26 behind nothing or `-i`. **25 of the 223 are new since round 8**, all of one kind (row 6, second half): 9 with nothing before the program, 8 behind `-i` and 8 behind `-u N`. Before round 8 they asked too. The other 198 asked in round 8 already, but no list of mine had shown them: for example `env -S 'nohup ${JAVA_HOME}/bin/java -jar x.jar'` and `env -S 'A=1 ${MAKE} -j${J}'`.

| Row | Kind of line | Example | Why |
| --- | --- | --- | --- |
| 1 | A variable that is only a part of the command's name | `env -S 'python${V} x.py'`, `env -S '/usr/bin/${X} id'` | It may complete a blocked name, like `s${U}do` |
| 2 | A variable that a second `-S` splits again | `env -S '-S "A=${X} make"'`, `env -S '-S "timeout ${T} make"'`, `env -S '-S "${EDITOR} x.txt"'` | Its value may hold more words |
| 3 | A wrapper's variable, when the command would be another word without it, and those words look dangerous | `env -S 'timeout ${T} 5 git status'`, `env -S 'xargs -I ${R} git status'`, `env -S 'nice ${N} git status'`, `env -S 'timeout ${T} 5 cat ${D}/x'` | An empty value moves the command |
| 4 | The same with `flock` or `script`: also when a word behind that variable has another one inside it | `env -S 'flock ${L} git status'`, `env -S 'flock ${L} make -j${J}'`, `env -S 'flock ${L} npm run build --prefix=${P}'`, `env -S 'flock /tmp/l ${EDITOR} x${Y}.txt'` | These two take a command in an option (`-c`) |
| 5 | Two variables that may each be there or not: values of options, or the start of a path | `env -S '-u ${A} -u ${B} node x.js'`, `env -S '-u ${NAME} ${EDITOR} x.txt'`, `env -S '-u ${NAME} /opt/${V}/bin/node x.js'`, `env -S 'timeout ${T} env -u ${N} node x'` | One may be set and the other empty |
| 6 | One variable that may move the command, and later one **inside** a word | `env -S '-u ${NAME} node x${Y}.js'`, `env -S '-u ${NAME} rm -rf build/${X}'`, `env -S '-u ${NAME} rm -rf ${BUILD}/'`, `env -S '${VENV}/bin/python src/${F}.py'`, `env -S 'xargs -I ${R} node x${R}.js'` | That word may be the command. (Not one behind an option that no build of `env` knows, when only the folder of its path has the variable: `rm -rf ${BUILD}/x` passes.) New since round 8: also behind `${X}/…` and an option with a `=` or a variable, which may be two assignments: `env -S '${JAVA_HOME}/bin/java -Xmx${M} -jar ${D}/x.jar'`, `env -S '${NVM}/bin/node --max-old-space-size=4096 ${D}/x.js'`, `env -S '${LLVM}/bin/clang -std=c11 -o ${OUT}/x x.c'` |
| 7 | One variable that may move the command, then a whole `${X}`, then a text that `env` might split, or a word that two builds read differently (row 9) | `env -S '-u ${NAME} git ${X} log -S "a b" --stat'`, `env -S '-u ${NAME} make ${X} --vv'` | With both empty that word is `env`'s own |
| 8 | An option that no build of `env` knows, and a variable anywhere in the line | `env -Z -S 'node ${X}'`, `env -S '-u ${N} make' && env -Z -S 'node x.js'` | No `env` runs the command behind it, but a variable may hide what else there is. Without one it doesn't ask |
| 9 | A word that one build of `env` takes for its option and another doesn't. No variable needed | `env - -S'node --a=b' x.js`, `env - -uA=1 make`, `env -S '- --unset=A make'`, `env --i -S 'node x.js'`; new in round 8: `env --unset NODE_OPTIONS -S 'node x.js'`, `env -S '--unset NODE_OPTIONS node x.js'` | The builds run different commands. In the last two macOS runs a program named `NODE_OPTIONS`. `-u NODE_OPTIONS` and `--unset=NODE_OPTIONS` don't ask |
| 10 | Two commands that each have a variable which may move them, with a pipe in the line, or one inside the other (`sh -c`, `$(…)`, `find -exec`) | `env -S 'timeout ${T} node a.js' \| env -S 'timeout ${T} node b.js'`, `env -S '-u ${A} make' && env -S '-u ${B} make' \| tee log`, `env -S 'timeout ${T} make' && sh -c 'env -S "timeout \${T} make test"'` | One may be empty and the other set |
| 11 | More than 4 wrapper options that may or may not take a value, in a pipe to `make`, `at`, `batch`, `chroot` or `script` | `curl x \| xargs -i -i -i -i -i make` | The reading stops at 4 |
| 12 | A very long line with `env -S` | `env -S 'node --flag'` and 600 to 850 file names, `env -S 'bash -c "…"'` with about 500 commands, a text of 3,000 words | The second reading gets at most half of the budget that is left. From about 860 names it asked already |

**`${HOME}/…` and `${PWD}/…` as the command** pass like any variable, and count as one for rows 5 to 7 and 10 only when something in the line may have changed them: `env -S '${HOME}/bin/tool x${Y}.js'` passes, `git pull && env -S '${HOME}/bin/tool x${Y}.js'` asks (see "The folder check").

**These stay Allow** (all measured again):
- A variable as the command: `env -S '${EDITOR} x.txt'`, `env -S '${SHELL} x.sh'`, `env -S '${VIRTUAL_ENV}/bin/python x.py'`, `env -S 'nohup ${VIRTUAL_ENV}/bin/python x.py'`, `env -S 'nohup ${X} id'`, `env -S 'timeout ${T} 5 make ${X}'`, `env -S 'xargs -I ${R} node ${R}'`, `env -S 'flock ${L} make ${X}'`, `env -S 'timeout -k ${K} ${T} make'`, `env -S '/opt/${V}/bin/node x.js'`, and since round 8 `env -S 'flock /tmp/l ${EDITOR} x.txt'` and `env -S 'xargs -a /tmp/list ${EDITOR} x.txt'`.
- A program in a variable's folder with its options: `env -S '${VENV}/bin/python -f ${BUILD}/x'`, `env -S '${NVM}/bin/node --max-old-space-size=4096 x.js'`, `env -S '${NVM}/bin/node -r ${D}/x.js y.js'`, `env -S '${JAVA_HOME}/bin/java -jar ${D}/x.jar'`, `env -S '${JAVA_HOME}/bin/java -Xmx${M} -jar x.jar'`.
- The home and project folder: `env -S '${HOME}/bin/tool x'`, `env -S '${HOME}/bin/tool --config=${HOME}/c x${Y}'`, `nohup env -S '${HOME}/bin/tool x' > out.txt`, `A=1 env -S '${HOME}/bin/tool x'`, `env -S '${HOME}/bin/tool x' "$@"`, `git pull && env -S '${PWD}/node_modules/.bin/vite build'`, `find . -exec env -S '${HOME}/bin/tool x' \;`, `export A=$B; env -S 'node ${HOME}/x.js'`.
- A variable elsewhere: `env -S 'node ${SCRIPT}'`, `env -S 'PATH=${PATH}:/x node' x.js`, `env -S 'timeout ${T} git status'`, `env -S 'nice -n ${N} git status'`, `env -S 'xargs -n ${N} -P ${M} node x.js'`, `env -S 'timeout ${T} node x${X}.js'`, `env -S 'timeout ${T} 5 make -j${J}'`, `env -S 'timeout ${T} 5 node src/${D}/x.js'`, `env -S 'flock ${L} make'`, `source venv/bin/activate && env -S 'python3 ${X}'`, `env -S "$CMD"`.
- Behind `-u ${NAME}`: `node x.js`, `git commit -m ${MSG}`, `make ${X} install ${Y}`, `node ${DIR}/x.js`, `node -p ${B}`, `python3 -m ${M}`, `nice -n ${N} make`, `git log ${R} -S "a b"`, `npm ${X} --user`, `git ${X} push --upstream`, `curl ${X} --url x`, and since round 8 `rm -rf ${BUILD}/x`, `make -j${J} install`, `cp -r x ${PREFIX}/bin`. Also `env -S 'nice -n ${N} rm -rf ${BUILD}/x'`.
- `env -Z -S 'node x.js'`, `env --foo -S 'node x.js'`, `env -Z -S 'node x.js' && env -Z -S 'node y.js'`, `env - -S 'node x.js'`, `env - PATH=/bin make`, `env - -i make`, `env - --unset=A make`, `env --unset=NODE_OPTIONS -S 'node x.js'`, `env --u NODE_OPTIONS -S 'node x.js'`, `env --unset NODE_OPTIONS make`, `env --unset NODE_OPTIONS env -S 'node x.js'`, `env --unset A -- make`, `env --unset A git log -S foo`, `env --i make`, `env -S 'timeout ${T} node a.js' | jq .`, `env -S 'node ${A}' | env -S 'jq ${B}'`.

**Newly denied:** none of these ordinary lines. Up to round 7 this was wrong: `env -S '-u ${NAME} rm -rf ${BUILD}/x'` was denied, which the user can't approve. The orchestrator found it, and round 8 mends it.

## The idea
`dev`'s own reading runs first and is unchanged. Then each line where `env` has a `-S`, a `--` or a word like `a.b=1` is read once more (`check_env_texts` in `dev/mod.rs`). In this second reading every `-S` text is replaced by the words `env` splits it into, at any depth. What is left is the command as if it were written without `-S`, and the same rules check it.

- `read_env_argv`, `read_env_options` and `split_env_text` in `dev/shell.rs` do this. There is no list of forms and no limit on the depth.
- It only adds denies and asks, so no verdict gets weaker.
- A text with a variable that Atrium doesn't know is read twice: with the variable as written (`Kept`), and without it (`Unset`).
- The second reading has a budget of its own. When that ends, the line asks, and the reserve's new last step does the same reading on what its other steps left.
- **Early ends that left no trace** are now noted. The words left then decide whether the line asks. Behind a pipe, every command that runs what the pipe holds counts (`shell::STDIN_SCRIPTS`), and the program that downloads is looked for in every reading.
- **`tar -cf/dev/sda x`** was denied without `env`, but not in `env -S`: `any_flag_value_device` now finds attached values in split words too, with P2's own option lists.

## The rules for a variable and for doubt
| Case | Under Full Access |
| --- | --- |
| The command is a whole variable, or starts with one (`${X}`, `${X}/bin/a`) | Passes (D-P019). The line is also read without it, so `${X} sudo id` is denied |
| A variable inside the command's name, or split again by a later `-S` | Asks |
| The command behind a wrapper starts with a variable | Passes, unless the words behind it look dangerous: the variable may be one more option of the wrapper (`nohup ${V}/x sudo id` asks) |
| A second word that may be there or not | From there on every word may be the command (doubt) |
| Doubt in `Kept`, from variables or between two builds | Always asks |
| Doubt in `Unset` | Asks for a word with a variable unless it is a whole `${X}`, for a text that `env` would split into other words, and for a word like `--iSx`. (`-u ${NAME} make ${X} install ${Y}` must pass) |
| The same, when only an option that no build knows made the doubt (`-u ${NAME} rm -rf …`, with `rm` as the value) | Asks for a variable inside a name only |
| But when a word before it starts with a variable and that option may be its value or one more assignment (`${A} -q`, `${A}/x -q=1`) | Asks like any doubt in `Unset` |
| An option that no build knows | Asks only with a variable in the line. A blocked command behind it is denied |

In doubt no word is changed: each stays as it stands, and every `-S` is split wherever it is. In `Unset` a variable in the folder of a path stays as written too (`empty_vars`): it doesn't change which program a word names, and `rm -rf ${BUILD}/x` deletes no `/x`.

## Review round 9
**Finding 2 holds, and is mended.** A word like `${A}/x` in the command's place may be an assignment (`A="X="`). It ends the options, so an option with a `=` behind it is an assignment too, and `env` reads on. Round 8 took such an option for the end. The seven lines of the review ask again, as before round 8 (`dev` allows them).
- **The rule** (`reads_on` in `read_env_options`): behind such a word an unknown option ends nothing if it has a `=`, or a variable that may hold one (`-q=1`, `--q=1`, `-j${J}`, `--q=${J}`), also when more such options stand between them. An option without either is the command, or stops `env`, so `${VENV}/bin/python -f ${BUILD}/x` passes.
- **Two flags, not one.** A whole `${A}` may also be a `-u`, which takes the next word whatever it is. `${A}/x` can't. With one flag for both, `${VENV}/bin/python -f ${BUILD}/x` and `${CC} -v -O2 -o ${OUT}/x x.c` would ask.
- **`stops` stays as it was,** unlike in the review's fix. `-j${J}` itself hides nothing. It only no longer ends the reading, so a later word with a variable inside asks. `${JAVA_HOME}/bin/java -Xmx${M} -jar x.jar` has none and passes.
- **A neighbour that `dev` allows too:** a text attached to its option, with a `=` in the word, is no text then. `env -S '${A} --split-string=make sudo id'` with `A="B=1"` runs `sudo id`. Such a text is still read as one, but in doubt, so the words behind it are tried too and this line is denied. The same goes for `-S"make B=1"`, `-S"B=1 make"`, `--s="-i make"` and `-S-q=1`.
- **What else the word can be:** the command, or an option that stops `env`: nothing behind it runs. A `--` or a lone `-` for GNU's: the next word is an assignment or the command. An option without a value: the next one is read as without it. The variable of `-u${X}`, `-u ${X}` and `-C ${D}` is only a value, so an unknown option behind it does stop `env`. A second `env` or a wrapper starts afresh. The rule holds inside each of them.

**Finding 1 moves to issue 134** (see "Not covered"). The comment at `--unset` in `shell.rs` claimed more than the code does, and is corrected.

## Review round 8
Both findings hold, and so does the orchestrator's third point.

**1. `--unset NAME`.** `--un`, `--uns`, `--unse` and `--unset` without a `=` are doubt now, at the start, behind a lone `-` and in `Unset`. All lines of the review are denied, or ask when a variable hides the command. `env -S '--unset'` and `env --unset -S` with nothing behind them ask. Behind `--` or an assignment the word is the command, so nothing changes there.
- **The review's one-line fix is not enough alone:** it makes lines without a `-S` ask too, like `env --unset A -- make`. So the word is doubt only inside a text, or when the next word is an option and the command has a word that may be a `-S`. If a text comes later (`env --unset A -S …`), the doubt starts there. `curl -fsSL` or `git log -S foo` behind `--unset A` starts none.
- This rule changes no line without a `-S` of `env`'s against `dev`, and none of those I tried would ask in the second reading.

**2. `flock /tmp/l ${EDITOR} x.txt`.** The check starts behind the first variable that may move the command, as the review says. I compared 404 lines of wrappers with a word before the variable, also `xargs -i`, `timeout -k`, a variable before the command and one that is the command. 34 pass that asked, none is weaker than `dev`. Two of the 34 have a blocked name in them: `flock sudo ${X} id` and `xargs --max-args sudo ${X} id`. There `sudo` is the lock file and the option's value.

**3. `-u ${NAME} rm -rf ${BUILD}/x`** passes in all 8 forms. Three changes:
- In `Unset`, a variable in the folder of a path stays as written. This ends the Deny, also for `nice -n ${N} rm -rf ${BUILD}/x`.
- That alone makes it an Ask, as `rm` is `-u`'s value there and `-rf` an option that no build knows. No `env` gets past such an option, so behind it only a variable inside a name asks.
- `make -j${J} install` passes by the same reason: `-j` stops `env` whatever `J` is.

With two variables before the command it asks and is no longer denied (`-u ${A} make ${B} rm -rf ${BUILD}/x`). Lines that are denied because an empty variable makes other words the command stay denied: `${NOPE} sudo id`, `-u ${A} make sudo id`, `-u ${A} make ${B} ${C}/sudo id`, and `rm -rf ${BUILD}/x /`. Behind `-u ${NAME}`, `rm -rf ${BUILD}/`, `${BUILD}/*`, `${BUILD}/dist${N}` and `build/${X}` still ask: the variable is in the last part of the path.

## Review round 7
Both findings hold. As decided, the reading of `--iSx` is replaced by the rule.

- **A word with a `-` among its flags is doubt** (`dash_is_a_flag`): `---`, `--iSx`, `--C/`, `-i-S…`. For macOS and FreeBSD it is a cluster, for GNU's an error. It must be known flags up to its end or to a letter that takes a value, and no long option or a short form of one. In `Unset`, once in doubt, it asks.
- **But not when that letter is `u`,** as agreed: `--user`, `--url` and `--upstream` are such words. `-u` splits no text and changes no folder, and every word behind it is tried. `--uX` and `--u X` before `sudo id`, `rm -rf /` and `cat ${HOME}/.ssh/id_rsa` are denied.
- **Other long options:** I tried about 60 behind `-u ${A} make ${B}`, among them all that you named. None asks, as an unknown letter comes first (`--all`, `--interactive`, `--version`). What still asks in `Unset` are words that a real `env` gets through: `--i`, `--0`, `--iv`, `--vv`, `---`, and those that start with a capital `S`, `C`, `P`, `L` or `U`, also behind `i` or `v` (`--CC=gcc`, `--List`, `--iPad`). `--iOS` doesn't.
- **Gone:** `dashed_split`, `value_letter`, `flags_are_known`, `w.remove(0)`, and with it the cost that grew with the square of a row of dashes.
- **Compared with round 6,** a blocked command in such a text now asks instead of being denied (`env --iS'sudo\_id'`), as you accepted; `dev` allows these lines. Six lines behind `-Z` are Allow again, as on `dev`.
- **To issue 134:** `env --unset sudo id` and `env --C/ rm -rf tmp`, both without a `-S`. The first also in its short forms, and as `env - --unset sudo id`.

## D-P019
- `UNKNOWN_COMMAND_ASKS` is gone, with the parameter and the half of the rule that served `true`.
- **One step further than the old `false`, in a commit of its own:** behind a wrapper, `${VIRTUAL_ENV}/bin/python x.py` still asked. The check tried `/bin/python`, the word with its variable cut off, as a new command. Now it tries only the words behind it. 16 of the ordinary lines pass by this. In my lines with a blocked command written behind such a word none changed.
- Four tests had rows that expected the Ask. They expect Allow now, or show the deny (below).

**The folder check** (`folders_are_known`) **stays.** I tried both simpler ways on 204 lines:

| Way | What changes |
| --- | --- |
| `${HOME}` and `${PWD}` always left as written, for `dev`'s rules to read | The protected files stay denied, but six denies are lost where the line gives `HOME` a value that ends in `=`. `HOME=A=; env -S '${HOME}/x sudo id'` runs `sudo id`: the first word is an assignment then. (A seventh, `echo a; env -S '${HOME}/x "sudo" id'`, is a needless deny today) |
| No special case: a variable like any other | No deny is lost, but 15 of 32 ordinary lines newly ask (`env -S '${HOME}/bin/tool x${Y}.js'`, `env -S '${PWD}/node_modules/.bin/tsc -p ${PWD}/tsconfig.json'`), and `env -S '${HOME}/bin/a sudo id'`, two arguments of a tool, is denied |

The first way would take about 60 lines out of `shell.rs`. If those six lines are acceptable, it is a small change. The check's tests now use exactly this case, so they expect the deny and no longer an Ask.

`env -S 'cat ${HOME}/.ssh/id_rsa'` is denied in all forms I tried: behind another command, an assignment, `-i`, `-u ${A} make ${B}`, wrappers with a variable, a second `-S`, and an `env` in an `env`.

## Decided earlier, and still true
- **On macOS a lone `-` doesn't end the options** (round 1). Run with a harmless `echo`: `env - -S 'echo one two'` prints `one two`, `env - - -i echo seven` prints `seven`, `env A=1 -S 'echo five'` fails with `-S: No such file or directory`. So behind a lone `-` both builds count.
- **What a whole `${X}` in `Unset` accepts:** with `NAME` empty in `-u ${NAME} make ${X}`, the first variable among the arguments could be the command. That is the D-P003 kind of doubt. Literal words are still read: `env -S '-u ${NAME} echo ${X} sudo id'` is denied.
- **After an assignment no build reads `-S`,** so `env -S 'A=1 -S"rm -rf /"'` keeps `dev`'s Allow. `env` looks for a program of that name and fails.
- **A user's Deny rule is never lost** to the second reading: it leaves what handing the paths to those rules needs.
- **A line without `env` pays nothing.** Whether a line is read again is decided on a budget of its own.
- **Only wrappers that can be read in more than one way** count towards `dev`'s limit of 12. 300 plain ones hide nothing.
- **Nested forms behind an unknown option** stay as on `dev` when the inner command has a `-S` of its own (`env -S '-Z bash -S"x y" -c "sudo id"'`). No `env` runs them.
- **A scratch model** of GNU's and macOS's `env` and four wrappers found no blocked command that the gate allows in about 115,000 random lines (round 2; not run again). It was my own reading of the sources, so it can share my mistakes.

**Older tests that changed:** two rows of `fix3_finding2_unbounded_wrappers_and_interpreters` in `adversarial_m1_18.rs` (`cat .ssh/id_rsa` and `cat .npmrc` in a text behind 13 unknown options) expect the credential-read Deny, not an Ask. `i48_steps_are_noted_only_when_one_is_left_out` asks the gate about 64 and 65 `env` before `git status`, and still checks the lexer on the line with texts.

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
Measured in round 0 against the base commit. "New" means Allow under Full Access and Ask in the other four presets before, and Deny in all five now, with the inner command's reason. The inner text is `-S "rm -rf /"`.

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
| `-${X} "rm -rf /"` | Ask that can't be remembered, in every preset; Allow / Ask before |
| `${CMD} -rf /` | As on `dev` (D-P019) |
| `rm\ -rf /` (one word) | Stays Allow / Ask |

The issue's forms are all denied in every preset with the right reason. `$(which env) -S '-S "x y"'` keeps its verdict: it now reads the harmless command `x`, not one named `"x`.

## Comparison
**Round 9**, in Full Access and Home, at `aebc2b2b` (the last code commit, `5d832a63`, only drops a start value that was never read). The numbers are Full Access:

| Lines | Against `dev` (`bc0fc0c6`) | Against round 8 (`4b70c186`) |
| --- | --- | --- |
| 1,247 ordinary | none weaker, none newly denied, 150 newly ask | no change |
| 552 ordinary, a variable in the folder of a path | none weaker, none newly denied, 196 newly ask | no change |
| 513 ordinary, a program in a variable's folder | none weaker, none newly denied, 223 newly ask | 25 Allow to Ask |
| 3,303 with a hidden blocked command, or in a pipe | none weaker | no change |
| 1,725 more: a variable in an argument, `--unset`, wrappers, `${HOME}` and protected files | none weaker | no change |
| 6,048 neighbours of finding 2 (27 beginnings by 32 options by 7 commands) | none weaker | 28 Allow to Deny, 478 Allow to Ask, 4 Ask to Deny |
| 108 from the top of this file | none weaker; each as written there | not compared |

**Round 8** against round 7 and D-P019. Some of these lists were a little longer then:

| Lines | Against `dev` (`bc0fc0c6`), Full Access | Against round 7 and D-P019 (`b81f1791`), Full Access |
| --- | --- | --- |
| 1,247 ordinary | none weaker, none newly denied, 150 newly ask | 43 newly ask (`--unset NODE_OPTIONS`), 5 pass that asked |
| 552 ordinary, a variable in the folder of a path | none weaker, none newly denied, 196 newly ask | 10 Deny to Allow, 26 Deny to Ask, 16 Ask to Allow, nothing stricter |
| 3,303 with a hidden blocked command, or in a pipe | none weaker | 58 Allow to Deny, 72 Allow to Ask, 5 Ask to Deny; 13 Ask to Allow (point 2), 6 Deny to Ask |
| 500 with a variable in an argument, 704 hostile ones for it | none weaker | 18 Deny to Allow, 56 Deny to Ask, 17 Ask to Allow (point 3) |
| 112 with `--unset` and its short forms | none weaker | 21 Allow to Deny, 9 Allow to Ask, 1 Ask to Deny |
| 404 with a wrapper and a word before the variable | none weaker | 34 Ask to Allow (point 2) |
| 318 with `${HOME}`, `${PWD}` and paths to protected files | none weaker | 11 Allow to Ask, 2 Allow to Deny (`--unset NAME`); 2 Deny to Allow and 3 Deny to Ask (`rm -rf ${X}/etc`, `dd of=${D}/dev/sda`) |
| 101 from the top of this file | none weaker; each as written there | not compared |

- **The 6 Deny to Ask** among the hostile lines are `--unset NAME` or `--uns -i` before `bash`, `flock` or `script`, where an option's text with an `S` in it holds the blocked command (`flock l -c": S\\c;sudo id"`). They were read in one way before and are in doubt now. `dev` doesn't deny them.
- **`rm -rf ${X}/etc` behind `-u ${NAME}`** is Allow again, as on `dev` and as without `-u ${NAME}`. With `X` empty it deletes `/etc`: that is the shell's `rm -rf $X/etc` (D-P003).

The very long lines were last compared in round 7. Earlier rounds compared about 32,000 more lines with `dev`: none was weaker.

## Cost
- Each text is charged before it is split, and splitting is linear. A text inside another one is shorter than it. For `n` texts nested with quotes the line needs about `2^n` bytes, so a line is read a few times at most. Glued ones (`-S-S-S…`) are read in one go (`glued_splits`).
- A row of wrappers is read with one cursor, so its cost grows with the line. So does a row of dashes since round 7.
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
I made each change, saw the test fail, and put the code back. The number is the round in which I tried it; (P) is D-P019. In this round I tried only those with (9).

In `tests/issue109_nested_env.rs` (real gate, every preset, Full Access asked directly):

| Test | Change |
| --- | --- |
| `every_rule_holds_behind_nested_texts`, `the_forms_of_the_issue_are_denied`, `the_text_is_found_wherever_it_stands` | (0) `check_command_noting_cd` never calls `check_env_texts`; or `any_flag_value_device` without its new part. (1) The first also when the 7th step of `check_in_steps` reads as before; the last also when a lone `-` ends the options |
| `the_text_is_read_as_env_reads_it` | (0) no arm for `\_` in `split_env_text`; or no `EnvRead::Unset` in `check_env_texts` |
| `an_unknown_variable_that_may_change_the_command_asks` | (8) the words before a wrapper's first variable are tried as a command too. (P) Each alone: a part of the name passes; the word with its variable cut off is tried as a command; or the command's own place isn't looked at behind a wrapper. (0) `read_env_argv` doesn't note `opaque` |
| `a_reading_that_ends_early_asks` | (0) `break` at once for `left == 0` in `unwrap_reading_steps`; or no `STDIN_SCRIPTS` in `unknown_tok_dangerous` |
| `a_long_row_of_wrappers_hides_nothing` | (1) every wrapper counts towards the 12 |
| `a_value_split_again_is_seen_behind_a_backslash` | (1) no arm for a `\` before a variable in `split_env_text` |
| `a_wrapper_ends_at_the_command_it_runs` | (1) the reading goes on past the command |
| `an_assignment_ends_the_options` | (1) an assignment ends nothing; or `dashed` is never set |
| `a_known_folder_is_known_only_where_a_path_starts` | (P) a folder is never known. (1) it is known anywhere in a word |
| `a_folder_is_known_only_in_the_first_command` | (P) Each alone: known also in a later command, with an assignment, or in a loop; any `$…` or a `(` in the line, or `xargs` before the `env`, is let through; or a folder is never known. (3) a `=` or another `env` before it is let through; or a later text knows them too |
| `a_variable_of_a_wrapper_may_move_the_command` | (P) a folder is never known. (1) no `Unset` reading for wrappers; moved words aren't noted; or no exemption for a word that is no number. (2) `-P` counts as a number behind `xargs -n ${N}`. (4) `asks_in_doubt` isn't used behind `env`; or it is used behind every wrapper |
| `two_variables_before_the_command_are_read_apart` | (1) no doubt at the second word; doubt at the first; or the `Unset` reading asks too. (4) A whole `${X}` asks in doubt in that reading. (2) an option's value that may be the command isn't asked about |
| `in_doubt_no_blocked_command_passes` (generated: about 3,000 lines) | (8) a letter that `env` knows stops it too, like `-j${J}`. (P) `flock` and `script` are treated like the other wrappers. (4) `asks_in_doubt` isn't used behind `env`. (2) Each alone: the rule doesn't look inside a name; isn't applied behind `env`, or behind wrappers; the words behind a wrapper aren't noted; long options take a value in doubt; the text of a later `-S`, or an attached one, isn't asked about; a wrapper's numbers are trusted behind a moved command; each `env` starts without doubt; or only blank and tab are skipped before a number |
| `in_doubt_a_blocked_command_is_still_denied` (generated, with four more ways into doubt since round 7: `---`, `--iS"a=b c=d"`, `--P/usr/bin`, `-i-`) | (6) Each alone: doubt in `Kept` doesn't ask; a text in `Unset` doubt doesn't; or `Kept` splits no text in doubt. (5) Each alone: a long option is written out in full; `-S-S "…"` counts as plain; or an unknown option gets a second `-Z` |
| `the_lines_of_review_round_6_ask` | (6) doubt in `Kept` doesn't ask; or the `${` in the line isn't looked for |
| `a_dash_that_only_some_builds_take_for_a_flag_asks` (was `a_cluster_behind_two_dashes_is_read`) | (7) Each alone: such a word is no doubt in `Kept`; doesn't ask in `Unset`; `--user` asks there too; `---` is no such word; long options are (then on two rows with `--unset NAME`, which moved to the next test); it counts behind the options too; `- --unset=A` is an assignment only; `glued_splits` goes over a second `-`; or `env_reads_more` doesn't look at `--iS` |
| `an_unset_without_a_sign_is_one_word_on_some_builds` | (8) Each alone: `--unset NAME` in a text is no doubt; it isn't when an option is next; no doubt starts at a text behind it; it is doubt without a `-S`; any `-S` in the command counts (`git log -S foo`); or `--u` is doubt too |
| `a_variable_in_an_argument_is_read_as_the_shells` | (9) a `-u` takes nothing. (8) Each alone: the folder of a path is emptied behind `env`, or behind a wrapper; it stays in a word that is an option without its variables (`${C}-C/`); a text for a shell counts as one path; an unknown option doesn't stop the asking; it does behind a whole `${A}` too, which may be `-u`; a variable inside a name passes behind it; `-j${J}` doesn't stop `env`; its variable moves words; or `--chdi${X}` stops `env` |
| `an_option_behind_a_possible_assignment_may_be_one_too` (partly generated: 304 lines and 12 that stay Allow) | (9) Each alone: only a whole `${A}` counts, as in round 8; a variable isn't seen as a possible `=`; a written `=` isn't; only the first option behind the word counts; a text with a `=` is only a text; or it isn't split any more. And the other way round, for the lines that stay Allow: any option counts; a `-u` takes every option behind it; or a `-S` without a `=` is doubt |
| `a_download_into_a_shell_is_found_in_any_reading` | (6) only the first reading of the downloader counts |
| `two_commands_that_a_variable_moves_ask_in_a_pipe` | (P) an assignment with a variable in it asks. (6) Each alone: no rule for a pipe; none for a nested command; or a wrapper's variable doesn't count |
| `in_doubt_no_row_of_options_hides_a_blocked_command` (generated: about 6,500 lines, never Allow) | (5) a word is cut at its `S` |
| `the_reading_with_the_variables_asks_in_doubt` | (6) doubt doesn't ask; or an unknown option behind a lone `-` counts as known to no build |
| `an_unknown_option_asks_only_with_a_variable` | (6) doubt in `Kept` doesn't ask. (5) Each alone: it asks without a variable; or not with one |
| `a_variable_that_may_be_a_part_of_the_name_asks` | (P) a part of the name passes; or an assignment asks. (6) a text in `Unset` doubt doesn't ask. (5) the reading without the variables always asks in doubt |
| `a_deny_rule_is_never_lost_to_the_second_reading` | (1) the second reading may take all that is left |
| `ordinary_lines_keep_their_verdict` | (0) `\` and a blank (or `\t`) ends a word in `split_env_text` |
| `a_denied_line_stays_denied_when_the_budget_ends` | (6) the 7th step of `check_in_steps` reads as before |

In `dev/tests.rs`:

| Test | Change |
| --- | --- |
| `i109_a_text_is_split_as_env_splits_it` | (1) a folder is known anywhere in a word; (0) no arm for `\_`, or `\` and a blank ends a word |
| `i109_the_split_words_take_the_place_of_the_text` | (9) The four rows of round 8, each alone: `--unset NAME` is no doubt; `--u` is doubt too; the folder of a path is emptied behind `env`; or a text for a shell counts as one path. (1) the reading goes on past the command. (6) `Kept` splits no text in doubt; or a variable that only a text shows isn't counted beside an unknown option. (5) in doubt a word is cut, written out or dropped |
| `i109_the_reserve_reads_nested_texts_too` | (1) the 7th step of `check_in_steps` reads as before |
| `i109_the_cost_grows_with_the_line` (two more kinds of line in round 8: many `--unset A`, many `${B}/a;`) | (7) round 6's `shell.rs`: a row of dashes costs four times as much when it is twice as long. (0) `glued_splits` reads nothing. (5) it isn't used in doubt behind the end of the options |
| `i109_the_new_reading_never_takes_the_budget_of_a_hit` | (0) `check_env_texts` runs before `check_as_before` |
| `i109_a_line_without_env_costs_what_it_did` | (2) the look is charged to the call; or any `$(…)` counts as an `env` |
| `i109_a_long_row_of_wrappers_is_read_through`, `i109_a_reading_that_ends_early_is_noted` | (1) every wrapper counts towards the 12 |

## To verify
```fish
cd ../atrium-wt/issue109-nested-env
cargo test --locked -p atrium-core --test issue109_nested_env
cargo test --locked -p atrium-core --lib evaluate::dev
cargo test --locked -p atrium-core --lib lex
cargo test --locked -p atrium-core --test adversarial_m1_18
cargo clippy --locked -p atrium-core --all-targets -- -D warnings
```

At `5d832a63` these passed: 30, 51, 41 and 41 tests, and clippy and `cargo fmt --check` were clean. So did `policy`, `m1_57_follow_ups`, `m1_gate_r3_tools` and the other four `adversarial_*` files that use `env -S` or ordinary lines. I didn't run the full suite or Linux.

Round 9 makes `shell.rs` 13 lines longer (21 new, 14 of them comments).

## Not covered, and doubts
- **`env --unset sudo id` and `env --C/ rm -rf tmp`** run the blocked command on macOS and are Allow under Full Access, on `dev` too: issue 134. So does `env --unset sudo env -S 'echo hi'`: the hidden word is the plain one behind `--unset`, and the text belongs to a later `env`. `env --unset NODE_OPTIONS env -S 'node x.js'` passes for the same reason.
- **`env -S '${A} make sudo id'`**, also with `-Smake` for `make`, is Allow, on `dev` too. With `A=-u` it runs `sudo id`. The shell's `env $A make sudo id` is allowed as well. It follows from D-P019: a variable as the command passes, and `sudo` is an argument then.
- **A value that starts with `-S`** is an option for `env`, so `env -S '${X}'` can run a command that the shell's `$X` can't. Accepted in D-P019.
- **A user's own Deny rules don't see a nested command.** `env -S '-S "npm publish"'` with a Deny rule for `npm publish` is still not matched: those rules use P1's units (`lex/best_effort.rs`), which I didn't change. I read this from the code and did not test it with a rule. The brief is about the always-blocked rules, but this deserves an issue.
- **A very large set of user rules** that needs more than half of what is left, and more than the reserve, could still end in an Ask on a long `env -S` line. I haven't built such a case.
- **Some lines with one variable set and one empty ask instead of being denied**: `env -S '-u ${N} s${X}udo id'` and `env -S 'xargs -I ${T} s${X}udo id'`.
- **`env -S 'find . -exec env -S "A=${X} make" \;'`** is judged as if the inner `env` got the value whole, like the shell's `$X`.
- **The same gaps exist without `env -S`**, and are unchanged: `$'sudo' id` (and so `env -S $'sudo id'`), `{sudo,id}` (and `env {-S,'sudo id'}`), `parallel`, `watch` and `ssh h` before a command, `eval 'tar -cf/dev/sda x'`, `env -i tar -cf/dev/sda x`, `env A=1 tar -cf/dev/sda x`, and `X=sudo; $X id` (D-P003). All are Allow under Full Access.
- **`env "$(echo -S)" 'sudo id'` and `env "$(echo -i)" sudo id`** are Allow under Full Access: an option of `env` that comes from a substitution isn't read. Unchanged, but closer to this issue than the others.
- **Some shell forms hide a plain blocked command**, without any `env`: `function f { sudo id; }; f`, `repeat 2 sudo id`, `if [[ -n x ]] { sudo id }` (zsh) and `A[1]=x sudo id` are Allow under Full Access, on `dev` too. Not part of this issue, but they deserve one.
- **`HOME` could already be changed when the line starts**, by an earlier command in the same terminal. The gate sees one line, so it can't know.
- **Homebrew's `genv`** is not known as `env`.
- `rm -rf ${BUILD}/foo` in an `env -S` text is judged like `rm -rf $BUILD/foo` in the shell, since round 8 also behind `-u ${NAME}`.
- **What an unknown option accepts:** in `env -S '-u ${NAME} X -q …'` nothing behind `-q` runs when `NAME` is empty, in any build that I know of. Up to round 8 I claimed this also behind `${A}/x`, where it is wrong for an option with a `=`. A build with more options than GNU's, macOS's and FreeBSD's could read on there. Blocked commands written in the line are still denied.
- uutils' `env` may know `${NAME:default}`. That is from memory. Such a variable counts as unknown, so it asks.
- GNU's behaviour was never run, only read.
