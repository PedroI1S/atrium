# issue109-nested-env handoff

Branch `agent/opus/issue109-nested-env`, issue 109. No contract change. Updated after review round 14. This version says what holds now; how each round got there is in git (`git log -- docs/agents/handoffs/issue109-nested-env.md`) and in the reviews.

## For Pedro: ordinary lines that newly ask (D-013)
Under Full Access these go from Allow to an Ask that can't be remembered. In the other presets they asked before too. A command that is itself a variable is no longer among them: it passes, as you decided in D-P019.

**How many:** 461 of 2,312 ordinary `env -S` lines that I made up, 465 after round 10 and 569 before it. The lines are chosen for their variables, so this says nothing about how often a real line asks. **Rounds 12 to 14 change no line of the five lists.** They add four rare kinds that the lists don't have: rows 13 to 16 below. Round 13 lets ``env -S "A=`date +%s` node x.js"`` pass again, and asks for other lines with a substitution instead (row 14).

| List | Lines | Ask, round 9 | Ask, round 10 | Ask, rounds 11 to 14 |
| --- | --- | --- | --- | --- |
| 1. 29 beginnings by 43 commands | 1,247 | 150 | 150 | 150 |
| 2. A variable in the folder of a path (`rm -rf ${BUILD}/x`), behind 12 beginnings | 552 | 196 | 196 | 196 |
| 3. A program in a variable or its folder, with its options (`${JAVA_HOME}/bin/java -Xmx${M} -jar x.jar`), behind 9 beginnings | 513 | 223 | 119 | 115 |
| **Together** | **2,312** | **569** | **465** | **461** |
| 4. `python -m x`, `node --inspect x.js`, `cargo test --release`, `make -C sub` and others as a program in a variable or its folder, behind 10 beginnings | 420 | 107 | 95 | 90 |
| 5. New: programs that are a whole variable or in its folder, with options and paths with variables (`${CP} -a ${SRC}/x ${DST}/y`), 72 behind 9 beginnings | 648 | 389 | 373 | 338 |

- **List 1:** 71 behind `flock` and a variable, 43 behind `--unset NODE_OPTIONS` (each of its lines, row 9), 21 with two variables for `xargs`, 9 behind `-u ${NAME}` and one more variable, 6 with a second `-S`. Without a beginning none asks.
- **List 2:** nearly all of the lines with two variables before the command, with `flock ${L}`, `xargs -I ${R}` or `timeout ${T} 5`, and three with `-u ${NAME}` (row 6).
- **List 3:** 44 behind `-u ${NAME}` (row 5), 24 with a whole `${CC}`, `${MAKE}` or `${EDITOR}` behind `nohup` or `timeout` (row 6), and 47 of the kind below.
- **List 4:** 88 behind `nohup`, `nice`, `timeout`, `time` or `xargs` (row 6), and 2 of the kind below. All lines with `make -C` and `git -C` ask too, but they asked on `dev` already, since `-C` may be `env`'s own. So do those with `cargo test` or `cargo build` behind `-i` and `-u N`.
- **List 5** has the lines that this branch asks about most: 284 of the 338 are behind `nohup`, `timeout`, `time`, `xargs` or `stdbuf`, nearly all with the program as a whole variable (row 6).

**What round 11 changes in these five lists,** against round 10 (56 lines pass that asked, 12 ask that passed; no other line changes):

| | Kind | Example | Why |
| --- | --- | --- | --- |
| Passes | A whole variable, one option that `env` doesn't know, any paths | `env -S '${PYTHON} -m pytest ${T}/a.py'`, `env -S '${NODE} --inspect ${D}/x.js'`, `env -S '${GREP} -rn foo ${D}/src'`, `env -S '${JAVA} -jar ${D}/x.jar'`, `env -S '${EDITOR} -n ${D}/x'` | Empty, the variable leaves `env` to stop at the option. As `-u` it takes the option, and the next word is the command, read by the usual rules |
| Passes | `java` and its like in a variable's folder behind `time`, `xargs`, `exec`, `stdbuf`, `caffeinate` or `sandbox-exec` | `env -S 'time ${JAVA_HOME}/bin/java -jar x.jar'`, `env -S 'xargs ${JAVA_HOME}/bin/java -cp x Main'` | See "`java` behind `time`" |
| Asks | A whole variable, an option that `env` knows, then two words that start with a variable | `env -S '${CP} -a ${SRC}/x ${DST}/y'`, `env -S '${PYTHON} -u ${D}/x.py ${D}/y'`, `env -S '${DIFF} -u ${D}/a ${D}/b'`, `env -S '${CC} -L ${LIB}/a -lfoo -o ${OUT}/x x.c'` | With `-u` for the first variable, the second may be an assignment and the third the command. `env -S '${A} ${S}/x ${D}/y'` asks for the same reason |
| Asks | The same with one word whose name is partly a variable | `env -S '${PYTHON} -u ${F}.py'` | With `-u`, `${F}.py` is the command, and its name isn't known. `env -S '${F}.py'` asks too |

### One kind that asks, though no blocked command can run
**The kind:** a program in a variable or in a variable's folder, then an option with a `=` or a variable in it, which `env` may take for an assignment, then a word with a variable inside it. No wrapper is before the program. Round 11 makes it smaller: with a plain option (`${PYTHON} -m pytest ${T}/a.py`, `${NODE} --inspect ${D}/x.js`) the line passes now.

| Example | `dev`, Full Access | This branch, Full Access |
| --- | --- | --- |
| `env -S '${CC} -std=c11 -o ${OUT}/x x.c'` | Allow | Ask |
| `env -S '${JAVA_HOME}/bin/java -Dx=1 -jar ${D}/x.jar'` | Allow | Ask |

It asks because the reading is in doubt behind the option, and in doubt every later word with a variable inside asks. D-P019 keeps the Ask for a line that `env` may read in more than one way, and these are such lines. Whether they should pass is yours to decide.

**Counted by hand,** each line read with every value below:

| | List 3 (513 lines) | List 4 (420 lines) | Together |
| --- | --- | --- | --- |
| (a) no value of the first variable reaches a blocked command | 42 | 2 | 44 |
| (b) a real reason to ask | 5 | 0 | 5 |
| (c) not settled by reading | 0 | 0 | 0 |

The five of (b) are `${VENV}/bin/pytest --cov=src tests/${T}` alone and behind `-i`, `-u N`, `A=1` and `A=${A}`. With `VENV="A="` the first two words are assignments, and `tests/${T}` is the command. Its name is inside the variable. Lists 1 and 2 have no line of this kind. The two of list 4 are `${CC} -L ${LIB} -lfoo -o ${OUT}/x x.c` and the same with `${LIB}/a`: there the option is one that some builds know.

**Why (a) holds, value by value.** "The option" is the word behind the program (`-m`, `--inspect`, `-std=c11`, `-Dx=1`, `-O2`, `-n`, `-j${J}`).

| First variable | What `env` does |
| --- | --- |
| empty | Stops at the option, which it doesn't know. `${CC} -L ${LIB} -lfoo …` stops at `-lfoo` or `-o` on a build that knows `-L`. For `${V}/bin/x` the command is `/bin/x` |
| `-u`, `-C`, `-P`, also `-a`, `-L`, `-U` | Takes the option for its value. Then comes `pytest`, or `${D}/x.js` and `${D}/x` (a variable as the command, D-P019), or one more option that stops `env` (`-O2`, `-o`, `-f`). (`-C` first fails, unless there is a folder named `-m`) |
| `-S`, `-vS`, `-iS` | The option is a text then, and is split into itself: `env` stops at it as when the variable is empty |
| `-i`, `-v`, and `-` on macOS and FreeBSD | Takes nothing. The option is next, and `env` stops |
| `-` on GNU | Ends the options, so it is like `--` in the next row: `-m` would be the program, and doesn't exist. `-std=c11` and `-Dx=1` are assignments, and then `-o` or `-jar` is the program, which doesn't exist either |
| `--` | The option is the command, if it has no `=`: no such program. If it has one, it is an assignment as in the next row |
| `B=1` | Only words with a `=` are passed over (`-std=c11`, `-Dx=1`, `-g=x`, and `-j${J}` if `J` holds one). The next word is the command: `-o`, `-jar`, `-O2` or `-f`, which don't exist, or `foo` and `${D}/x.js` |
| Any of these before `/bin/java` | `B=/bin/java` is an assignment, as in the row above. `-u/bin/java` and `-C/bin/java` are options with their value, so the next option stops `env`. `-S/bin/java` runs `/bin/java`. `-i/bin/java`, `-/bin/java` and `--/bin/java` stop it. A value that ends in a comment (`-S-u #`, `-S-a #`, `-S-- #`) drops `/bin/java`, and is then like `-u`, `-a` or `--` above: `env` stops at the next option, or gets to `${D}/x.js`, a variable as the command (D-P019). I ran the first and the last |
| `-Ssudo` | Runs `sudo`. That is the value accepted in D-P019, and it does so in each line that starts with a variable |

I ran the forms of these rows on this Mac with a harmless `echo` behind them, and they end as written. GNU's side, and `-L` and `-U`, are read only.

### The other kinds

| Row | Kind of line | Example | Why |
| --- | --- | --- | --- |
| 1 | A variable that is only a part of the command's name | `env -S 'python${V} x.py'`, `env -S '/usr/bin/${X} id'` | It may complete a blocked name, like `s${U}do` |
| 2 | A variable that a second `-S` splits again | `env -S '-S "A=${X} make"'`, `env -S '-S "timeout ${T} make"'`, `env -S '-S "${EDITOR} x.txt"'` | Its value may hold more words |
| 3 | A wrapper's variable, when the command would be another word without it, and those words look dangerous | `env -S 'timeout ${T} 5 git status'`, `env -S 'xargs -I ${R} git status'`, `env -S 'nice ${N} git status'`, `env -S 'timeout ${T} 5 cat ${D}/x'` | An empty value moves the command |
| 4 | The same with `flock` or `script`: also when a word behind that variable has another one inside it | `env -S 'flock ${L} git status'`, `env -S 'flock ${L} make -j${J}'`, `env -S 'flock ${L} npm run build --prefix=${P}'`, `env -S 'flock /tmp/l ${EDITOR} x${Y}.txt'` | These two take a command in an option (`-c`) |
| 5 | Two variables that may each be there or not: values of options, or the start of a path | `env -S '-u ${A} -u ${B} node x.js'`, `env -S '-u ${NAME} ${EDITOR} x.txt'`, `env -S '-u ${NAME} /opt/${V}/bin/node x.js'`, `env -S 'timeout ${T} env -u ${N} node x'` | One may be set and the other empty |
| 6 | One variable that may move the command, and later one **inside** a word | `env -S '-u ${NAME} node x${Y}.js'`, `env -S '-u ${NAME} rm -rf build/${X}'`, `env -S '-u ${NAME} rm -rf ${BUILD}/'`, `env -S '${VENV}/bin/python src/${F}.py'`, `env -S 'xargs -I ${R} node x${R}.js'` | That word may be the command. (Not one behind an option that no build of `env` knows, when only the folder of its path has the variable: `rm -rf ${BUILD}/x` passes.) Also behind `${X}/…` and an option with a `=` or a variable, which may be two assignments: `env -S '${JAVA_HOME}/bin/java -Xmx${M} -jar ${D}/x.jar'`. **Behind a wrapper** a whole `${X}` counts always (`env -S 'nohup ${PYTHON} -m pytest ${T}/a.py'`, `env -S 'nohup ${CC} -std=c11 -O2 x.c'`, `env -S 'nohup ${MAKE} -j${J} install'`). `${V}/x` counts only behind one that may take it for an option: `env -S 'flock /tmp/l ${JAVA_HOME}/bin/java -jar x.jar'`, and the same with `script`; behind `time`, `xargs`, `exec`, `stdbuf`, `caffeinate` and `sandbox-exec` since round 11 only if more than plain options follow (`env -S 'time ${V}/bin/x -c "a b"'`, `env -S 'xargs ${V}/bin/x sudo'`). New in round 11: a whole `${A}` that may be a `-u`, see the table above |
| 7 | One variable that may move the command, then a whole `${X}`, then a text that `env` might split, or a word that two builds read differently (row 9) | `env -S '-u ${NAME} git ${X} log -S "a b" --stat'`, `env -S '-u ${NAME} make ${X} --vv'` | With both empty that word is `env`'s own |
| 8 | An option that no build of `env` knows, and a variable anywhere in the line | `env -Z -S 'node ${X}'`, `env -S '-u ${N} make' && env -Z -S 'node x.js'` | No `env` runs the command behind it, but a variable may hide what else there is. Without one it doesn't ask |
| 9 | A word that one build of `env` takes for its option and another doesn't. No variable needed | `env - -S'node --a=b' x.js`, `env - -uA=1 make`, `env -S '- --unset=A make'`, `env --i -S 'node x.js'`; new in round 8: `env --unset NODE_OPTIONS -S 'node x.js'`, `env -S '--unset NODE_OPTIONS node x.js'` | The builds run different commands. In the last two macOS runs a program named `NODE_OPTIONS`. `-u NODE_OPTIONS` and `--unset=NODE_OPTIONS` don't ask |
| 10 | Two commands that each have a variable which may move them, with a pipe in the line, or one inside the other (`sh -c`, `$(…)`, `find -exec`) | `env -S 'timeout ${T} node a.js' \| env -S 'timeout ${T} node b.js'`, `env -S '-u ${A} make' && env -S '-u ${B} make' \| tee log`, `env -S 'timeout ${T} make' && sh -c 'env -S "timeout \${T} make test"'` | One may be empty and the other set |
| 11 | More than 4 wrapper options that may or may not take a value, in a pipe to `make`, `at`, `batch`, `chroot` or `script` | `curl x \| xargs -i -i -i -i -i make` | The reading stops at 4 |
| 12 | A very long line with `env -S` | `env -S 'node --flag'` and about 260 file names (`file12.js`), `env -S 'node ${X}'` and about 200, `env -S '${PYTHON} -u x.py'` and about 140 (200 before round 11) | Each further reading takes its share of at most half of the budget that is left. On `dev` it asks from about 520 names. Measured again in rounds 11 to 13, in steps of 20 names. The numbers here before (600 to 850) were too high |
| 13 | New in round 12: a variable at the start of the command, then text, then a second variable or a `$(…)`, unless a `/` comes right behind the first one | `env -S '${ARCH}-${OS}/bin/gcc x.c'`, `env -S '${PREFIX}-tools/${SUB}/gcc x.c'`, `env -S '${D}$(date)/x y'` | With a `-` in the first one it may be a text whose blanks are in the second (`${B}Srm${C}/etc`, and `${B}S-C/${C}/x`, so a `/` before the second one doesn't help). `${D}/${SUB}/tool`, `${ROOT}${SUFFIX}/bin/tool` and `"${D}/a b"` pass |
| 14 | New in round 13, in place of round 12's row: a `$(…)` or `` `…` `` with a blank in it, in a text, when it isn't clear that the shell runs it or where it ends. **(a)** The `env` is in an inner line. **(b)** The command also has a `$(` or a backtick that the shell leaves as it is, or a single `$` right before a closing quote (since round 14 `$$` passes there), or a `<(…)`. **(c)** The substitution has a comment, a `<<`, a `case`, a `$'…'` or a backtick inside backticks. **(d)** The old `$[…]` | **(a)** `bash -c 'env -S "A=$(date +%s) node x.js"'`, `X=$(env -S "A=$(date +%s) node x.js")`, `find . -exec env -S "A=$(date +%s) node" {} \;`. **(b)** ``env -S "A=$(date +%s) git commit -m" 'fix `foo`'``, `env -S "A=$(date +%s) grep" 'foo$' f`. **(c)** `env -S "X=$(git log --format='%h # %s') node x.js"`. **(d)** `env -S "node $[1+2]"` | See "Review round 13". On the line itself, in `"…"` or in `'…'`, a substitution passes: ``env -S "A=`date +%s` node x.js"``, `env -S "PATH=$(dirname $(which node)):\${PATH} node x.js"`, `env -S "A=$(date +%s) awk" '{print $1}' f`, `env -S 'bash -c "echo \$(date +%s)"'`. One without a blank passes everywhere: `bash -c 'env -S "node $(pwd)/x.js"'` |
| 15 | New in round 12: a newline, `\v`, `\f` or `\r` character between two words of a text. Since round 13 also at its end, behind an option | `env -S 'A=1⏎node x.js'` (⏎ is a real newline), `env -S 'tail -f⏎' x.log` | GNU's `env` 8.30 to 8.32 keeps it in the word. At the start of the text, at the end behind a word that is no option (`env -S 'node x.js⏎'`), or inside quotes, it doesn't ask |
| 16 | New in round 14: in a text in `"…"`, a shell variable without braces and right behind it **(a)** a `:s`, `:gs`, `:W` or `:F` with a blank or quote later on, or **(b)** a `[…]` with a blank or quote in it. **(c)** A `$$` right before a `(`, or before a `{` with more than a name | **(a)** `env -S "docker run $IMG:stable node x"`, `env -S "scp $HOST:server.log ."`, `env -S "A=$HOME:src node x"`. **(b)** `env -S "node $X[ 1 ]"`. **(c)** `env -S "echo $$(date)"` | zsh, the shell of macOS, takes `:st…t…t` for "replace" and `[ 1 ]` for an index, with the blanks in them; bash doesn't. With braces it passes (`${IMG}:stable`), and so do `$IMG:latest`, `$HOST:$PORT`, `$HOST:8080`, `$X[1]` and every other `$$` |

**`${HOME}/…` and `${PWD}/…` as the command** pass like any variable, and count as one for rows 5 to 7 and 10 only when something in the line may have changed them: `env -S '${HOME}/bin/tool x${Y}.js'` passes, `git pull && env -S '${HOME}/bin/tool x${Y}.js'` asks (see "The folder check").

**These stay Allow** (all measured again):
- A variable as the command: `env -S '${EDITOR} x.txt'`, `env -S '${SHELL} x.sh'`, `env -S '${VIRTUAL_ENV}/bin/python x.py'`, `env -S 'nohup ${VIRTUAL_ENV}/bin/python x.py'`, `env -S 'nohup ${X} id'`, `env -S 'timeout ${T} 5 make ${X}'`, `env -S 'xargs -I ${R} node ${R}'`, `env -S 'flock ${L} make ${X}'`, `env -S 'timeout -k ${K} ${T} make'`, `env -S '/opt/${V}/bin/node x.js'`, and since round 8 `env -S 'flock /tmp/l ${EDITOR} x.txt'` and `env -S 'xargs -a /tmp/list ${EDITOR} x.txt'`.
- A program in a variable's folder with its options: `env -S '${VENV}/bin/python -f ${BUILD}/x'`, `env -S '${NVM}/bin/node --max-old-space-size=4096 x.js'`, `env -S '${NVM}/bin/node -r ${D}/x.js y.js'`, `env -S '${JAVA_HOME}/bin/java -jar ${D}/x.jar'`, `env -S '${JAVA_HOME}/bin/java -Xmx${M} -jar x.jar'`. Since round 10 also behind `nohup`, `nice`, `nice -n ${N}`, `timeout 5`, `timeout ${T}`, `setsid`, `nohup env` and the like, and behind `A=1` or `--`: `env -S 'nohup ${JAVA_HOME}/bin/java -jar x.jar'`, `env -S 'timeout ${T} ${JAVA_HOME}/bin/java -jar x.jar'`, `env -S 'A=1 ${MAKE} -j${J} install'`, `env -S '-- ${JAVA_HOME}/bin/java -Xmx${M} -jar x.jar'`.
- A whole variable with options: `env -S '${PYTHON} -u -m pytest -q ${T}/a.py'`, `env -S '${RG} -u -i -n foo ${D}/src'`, `env -S '${SORT} -u -S 2G ${D}/x'`, `env -S '${CC} -L . -lfoo -o ${OUT}/x x.c'`, `env -S '${EDITOR} -- ${D}/x.txt'`, `env -S '${MAKE} V=1 -j8 ${D}/x'`. Since round 11 also `env -S '${PYTHON} -m pytest ${T}/a.py'`, `env -S '${GREP} -- -v ${D}/x'`, `env -S '${MAKE} V=1 -i ${D}/x'`, `env -S '${SORT} -u -S2G ${D}/x'`.
- The home and project folder: `env -S '${HOME}/bin/tool x'`, `env -S '${HOME}/bin/tool --config=${HOME}/c x${Y}'`, `nohup env -S '${HOME}/bin/tool x' > out.txt`, `A=1 env -S '${HOME}/bin/tool x'`, `env -S '${HOME}/bin/tool x' "$@"`, `git pull && env -S '${PWD}/node_modules/.bin/vite build'`, `find . -exec env -S '${HOME}/bin/tool x' \;`, `export A=$B; env -S 'node ${HOME}/x.js'`.
- A variable elsewhere: `env -S 'node ${SCRIPT}'`, `env -S 'PATH=${PATH}:/x node' x.js`, `env -S 'timeout ${T} git status'`, `env -S 'nice -n ${N} git status'`, `env -S 'xargs -n ${N} -P ${M} node x.js'`, `env -S 'timeout ${T} node x${X}.js'`, `env -S 'timeout ${T} 5 make -j${J}'`, `env -S 'timeout ${T} 5 node src/${D}/x.js'`, `env -S 'flock ${L} make'`, `source venv/bin/activate && env -S 'python3 ${X}'`, `env -S "$CMD"`.
- Behind `-u ${NAME}`: `node x.js`, `git commit -m ${MSG}`, `make ${X} install ${Y}`, `node ${DIR}/x.js`, `node -p ${B}`, `python3 -m ${M}`, `nice -n ${N} make`, `git log ${R} -S "a b"`, `npm ${X} --user`, `git ${X} push --upstream`, `curl ${X} --url x`, and since round 8 `rm -rf ${BUILD}/x`, `make -j${J} install`, `cp -r x ${PREFIX}/bin`. Also `env -S 'nice -n ${N} rm -rf ${BUILD}/x'`.
- `env -Z -S 'node x.js'`, `env --foo -S 'node x.js'`, `env -Z -S 'node x.js' && env -Z -S 'node y.js'`, `env - -S 'node x.js'`, `env - PATH=/bin make`, `env - -i make`, `env - --unset=A make`, `env --unset=NODE_OPTIONS -S 'node x.js'`, `env --u NODE_OPTIONS -S 'node x.js'`, `env --unset NODE_OPTIONS make`, `env --unset NODE_OPTIONS env -S 'node x.js'`, `env --unset A -- make`, `env --unset A git log -S foo`, `env --i make`, `env -S 'timeout ${T} node a.js' | jq .`, `env -S 'node ${A}' | env -S 'jq ${B}'`.

**Newly denied:** none of the lines in the five lists. **But a program in a whole variable with a blocked name as its argument is denied, and the user can't approve that.** `dev` allows these lines:
- Since an earlier round (measured at rounds 9 and 10, not before): `env -S '${GREP} sudo docs'`, `env -S '${GREP} -r sudo .'`, `env -S '${GREP} -i sudo docs'`, `env -S '${APT} -y install sudo'`. Without the variable `sudo` is the command, or may be, so this follows from the rule that denies `${NOPE} sudo id`. My lists have no such line, and this file didn't say it before.
- New in round 11, where the option before it is one that `env` knows and that takes a value: `env -S '${MAN} -a sudo'`, `env -S '${WHICH} -a sudo'`, `env -S '${GREP} -u sudo docs'`, `env -S '${RG} -P sudo docs'`. As a `-u` the variable takes that option, and `sudo` runs.
- A text in one word passes: `env -S '${GREP} -e "sudo id" docs'`. So does the shell's `$GREP -r sudo .`, and any line with the program written out.

Up to round 7 `env -S '-u ${NAME} rm -rf ${BUILD}/x'` was denied too. The orchestrator found it, and round 8 mends it.

## The idea
`dev`'s own reading runs first and is unchanged. Then each line where `env` has a `-S`, a `--` or a word like `a.b=1` is read once more (`check_env_text` in `dev/mod.rs`). In this second reading every `-S` text is replaced by the words `env` splits it into, at any depth. What is left is the command as if it were written without `-S`, and the same rules check it.

- `read_env_argv`, `read_env_options` and `split_env_text` in `dev/shell.rs` do this. There is no list of forms and no limit on the depth.
- It only adds denies and asks, so no verdict gets weaker.
- A text with a variable that Atrium doesn't know is read twice: with the variable as written (`Kept`), and without it (`Unset`). If a whole `${A}` stands where an option may, it is read a third time with that variable as a `-u` (`Taken`): the word behind it is gone too.
- The second reading has a budget of its own. When that ends, the line asks, and the reserve's new last step does the same reading on what its other steps left.
- **Early ends that left no trace** are now noted. The words left then decide whether the line asks. Behind a pipe, every command that runs what the pipe holds counts (`shell::STDIN_SCRIPTS`), and the program that downloads is looked for in every reading.
- **`tar -cf/dev/sda x`** was denied without `env`, but not in `env -S`: `any_flag_value_device` now finds attached values in split words too, with P2's own option lists.

## The rules for a variable and for doubt
| Case | Under Full Access |
| --- | --- |
| The command is a whole variable, or starts with one (`${X}`, `${X}/bin/a`) | Passes (D-P019). The line is also read without it, so `${X} sudo id` is denied |
| A variable inside the command's name, or split again by a later `-S` | Asks |
| The command behind a wrapper is a whole variable | Passes, unless the words behind it look dangerous: it may be nothing, or one more option of the wrapper (`nohup ${X} sudo id` asks) |
| It is `${V}/x`, behind a wrapper that takes no option with a path (`takes_no_path`) | Passes, whatever is behind it: those are its arguments (`nohup ${V}/x sudo id`). The last wrapper counts. Behind any other one it is like a whole variable |
| A second word that may be there or not | From there on every word may be the command (doubt) |
| Doubt in `Kept`, from variables or between two builds | Always asks |
| Doubt in `Unset` | Asks for a word with a variable unless it is a whole `${X}`, for a text that `env` would split into other words, and for a word like `--iSx`. (`-u ${NAME} make ${X} install ${Y}` must pass) |
| The same, when only an option that no build knows made the doubt (`-u ${NAME} rm -rf …`, with `rm` as the value) | Asks for a variable inside a name only |
| But when a word before it starts with a variable and that option may be one more assignment (`${A} -q=1`, `${A}/x -q=1`) | Asks like any doubt in `Unset` |
| A whole `${A}` in the place of an option, before an option, an empty word, a word with a `=` or a variable, or a wrapper | The line is read once more from the word behind that one (`Taken`), by all the rules above. A plain word doesn't count: `${A} make sudo id` passes (D-P019) |
| More words behind a variable in the command's place, unless a `/` comes right behind the variable (`${B}S"rm -rf /etc"`): any of the six blanks, a `\`, a quote, a second variable or a substitution | Asks: with a `-` in the variable it is a text for `env`. Variables in a row count as one (`${A}${B}/x` is `${X}/x`) |
| A program named by a substitution (`$(which nohup)`), in quotes or not | Is that program in every place (`program_of`) |
| What the shell runs in a text (`$(…)`, `` `…` ``, `$((…))`, `${X:-…}`) | Goes into the word as it stands, up to where the shell ends it (`shell_run`). Asks when it isn't clear that the shell runs it, or where it ends. The output is unknown, like the shell's `$X` |
| A parameter without braces in a text (`$$`, `$?`, `$X`) | `$$` is one thing: its second `$` starts nothing. Asks where the shells take more for a part of it, or where the lexer took the `$` for a start (`parameter`, `starts_behind_a_number`, `zsh_goes_on`) |
| An option that no build knows | Asks only with a variable in the line. A blocked command behind it is denied |

In doubt no word is changed: each stays as it stands, and every `-S` is split wherever it is. In `Unset` a variable in the folder of a path stays as written too (`empty_vars`): it doesn't change which program a word names, and `rm -rf ${BUILD}/x` deletes no `/x`.

## Review round 14
Both findings hold and are fixed. The first line of finding 1 was denied all along.

**Finding 1: `$$` is one thing.** The shell takes `$$` for its number, so the `(` or `{` behind it is plain text that `env` splits. `shell_run` took the second `$` for a start and the rest up to the `)` for one word. Now `$$` is a run of its own, with the pairs taken from the left. Where a `(` or `{` follows, it also asks, because the lexer still reads it the other way. A command found behind it is denied.
- `env -S "-u $$( -S 'sudo id' )"` is Deny on `dev` and in round 13 too: `dev`'s own reading looks into the "`$(…)`" and finds `sudo id` as code. With the command hidden once more (`-S sudo\\_id`, `-S 's\\udo id'`) it was Allow, and is Deny now.
- `env -S "-u $${ -S sudo\\_id }"`: Allow before, Deny now. `env -S "-u $(echo N$${) sudo id })"`: Allow before, Ask now.
- **Why no other one-character parameter has this fault:** only `$$` ends in a `$`, which the scanners take for a new start; behind `$#`, `$?` or `$1` a `(` is plain for them too. In zsh `$#$` ends so as well, and has the same rule.
- **zsh takes more for a part of an unbraced parameter**, which the generated list showed: a subscript (`$X[ 1 ]`) and a modifier (`$X:s/a/N x/`), with the blanks in them. bash doesn't. `env -S "-u $X[ 1 ] sudo id"` was Allow on `dev` and in round 13. It asks now, and that is the price in row 16.
- **A plain `$` in front** (`"\\\$$X[ 1 ]"`) moves the pairs one further on, so both ways of pairing are looked at.
- **`$` and a `\` with a newline** (`"$\⏎(…)"`): bash and dash join them, zsh and ksh don't. The command could count as `None` although bash ran something in it, so `env -S "-u '$\⏎(printf %s 'a b' )' sudo id"` was Allow. It is Deny now. What `dev`'s lexer makes of such a line without `env -S` is issue 134.

**Finding 2: an open `$(` with `Runs::None`** is looked for once in a text now (`no_end`). None of the other scans is repeated: with `All` and `Unclear` an open run or backtick takes the rest of the text, and an open `${` in `'…'` does too. Seven kinds of line in the cost test cover them.

**The generated list,** built as in round 13 (bash and zsh run each line with functions for `env` and `sudo`): 37 parameters, 11 signs behind them, outside and inside a run, in 7 kinds of line. I ran 139,424 lines, 4 of every 15.

| Lines | `dev` | Round 13 | Round 14 |
| --- | --- | --- | --- |
| `sudo` runs in 61,411, of them Allow | 41,505 | 1,272 | 27 |
| `sudo` doesn't run in 78,013, of them Allow | 61,990 | 21,662 | 17,722 |

I looked at all 27. In each the command is in what a substitution gives, or the substitution is broken and gives nothing. All are Allow on `dev` too:
- **19** have it in the quoted words of an `echo`: `env -S "-u $(echo N$1') -S sudo\\_id ')"`. See "What the output holds" in round 13.
- **8** have it in a `${X:-…}`, or behind a nested or broken substitution: `env -S "-u ${X:-N$$${} -S sudo\\_id }}"`.

**One kind to decide on, not new and not about `$$`:** `env -S "-u ${X:-N -S sudo\\_id }"` is Allow on `dev` and now, and with no `X` both shells give `env` a text that runs `sudo id`. Here the words are in the line, so they could be read, unlike a command's output. `env -S "-u ${X:-N sudo id }"` is denied, because `dev` reads the default as code. I left it: it belongs to neither finding.

**Against round 13:** where `sudo` runs, 188 lines go from Deny to Ask and none to Allow. Where it doesn't, 124 go from Ask to Allow and 3,940 from Allow to Ask: 3,819 of these have a `$$`, a `$(`, a `[` or a `:s` in them, and most others a `$` before a `\` and a newline, which the list is made of.

## Review round 13
Findings 1, 2 and 4 hold and are fixed. Finding 3 holds in part: its first line was denied all along, but other lines of that kind were Allow.

**Findings 1 and 2: what the shell runs in a text.** `shell_run` finds where it ends with the shell reading's own `scan_paren` and `scan_dollar_brace`, for `$(…)`, `$((…))`, `` `…` `` and `${X:-…}` alike. The whole run goes into the word, so no blank, quote, `\` or `#` in it is `env`'s. `in_run`, `run_end`, `no_end` and the backtick rule in `read_env_argv` are gone. All lines of the review are Deny, and ``env -S "A=`date +%s` node x.js"`` passes again.

**Which quotes the text came from.** A word no longer says it, so the shell reading notes it for each command (`Runs`):

| The command has | `Runs` | A `$(…)` or a backtick in the text is |
| --- | --- | --- |
| no `$(` or backtick that the shell leaves as it is | `All` | a run, in any quotes of `env`'s |
| only such ones (`'…'`, behind a `\`) | `None` | plain for `env`: the blanks inside a backtick pair split, and also those in a `$(…)` in `env`'s own `'…'`. Elsewhere `env` refuses the `$(`, and it is read as one word |
| both, or a `<(…)`; or `env` is in an inner line or behind `find -exec` | `Unclear` | a run. It asks if there is a blank, a quote, a `\` or a `$` in it, since then the two readings differ |

It also asks, instead of guessing, where `scan_paren` may end elsewhere than the shell: no end is found, a comment, a `<<`, a `case`, a `$'…'`, or a word that goes on in the next line (`misleads`). So does the old `$[…]`, a `'` in a `${…}`, and a `\` right before a run (`"-u \\$(printf N) …"`: the output may start with anything). I ran the harmless form of these with `echo` in bash and zsh. A `case` with `x)` in a `$(…)` is a syntax error in this Mac's bash and works in zsh.

**What the output holds** can't be known, and `env` splits it again when it is in the text. What we answer:

| Line | Verdict | Why |
| --- | --- | --- |
| `env -S "$(cat f) sudo id"` | Allow, on `dev` too | It is `$(cat f) sudo id` and `env -S '${A} make sudo id'`: an unknown word as the command passes (D-P003, D-P019) |
| `env -S "-u $(printf 'N -i') sudo id"` | Deny, Allow on `dev` | The output is the value of `-u` in our reading, whatever is in it, so `sudo` is the command |
| `env -S "-u $(true) make sudo id"` | Allow, on `dev` too | With no output `make` is the value and `sudo` runs. The same as `env -u $(true) make sudo id` without `-S` |

I added no rule here: it would ask for every substitution in a text, and the shell's own forms pass.

**Finding 3: a blank at the end, for GNU's `env` 8.30 to 8.32.** `env -S '-u⏎' sudo id` is Deny on `dev`, in round 12 and now. So are the forms with `\v`, `\f`, `\n`, `\r`, `-iu` and `-C`. With the command written behind the text, `dev`'s own reading finds it. Really Allow were the lines where that command is hidden once more: `env -S '-u⏎' -S 'sudo id'`, `env -S '-S "-u\r" sudo id'`, `env -S '-u⏎' "$(which sudo)" id` and `env -S 'xargs -I⏎' R -S 'sudo id'`. They ask now: a blank at the end is kept when the last word starts with a `-`. `env -S 'tail -f⏎' x.log` asks too, `env -S 'node x.js⏎'` doesn't.

**Finding 4:** the comment at `unknown_command_asks`, row 13 and the table of rules say it right now, and `env -S '${PREFIX}-tools/${SUB}/gcc x.c'` is among the lines for you, Pedro. The code is as it was.

**A new generated list, with the real shells as the model.** Each line has a substitution of one of these kinds, in many quotes, places and inner lines. bash and zsh ran each one with an empty `PATH` and with functions in the place of `env` and `sudo`, so nothing real ran. The function for `env` writes down the words that it gets, and a script of mine splits them by `env`'s rules and says whether `sudo` would run. So the shell's side is run, and `env`'s side is my reading of it.

| Lines | `dev` | Round 11 | Round 12 | Round 13 |
| --- | --- | --- | --- | --- |
| `sudo` runs in 58,457, of them Allow | 39,732 | 23,853 | 13,536 | 114 |
| `sudo` doesn't run in 42,141, of them Allow | 30,570 | not run | 17,005 | 7,949 |

The 114 that are left, all Allow on `dev` too:
- **70** are in outer backticks with a `\'` or `\_` inside. `dev` misreads those without any `env` too, see "Not covered".
- **20** have a substitution that prints nothing, because its own syntax is wrong (``env -S "`printf N '\\' '` sudo id"``). That is `$(true) sudo id`.
- **24** have the shell's `$X` in the command's place (`env -S "$X sudo id"`), D-P003.

**Weaker than round 12, never than `dev`:** where `sudo` runs, 20 lines go from Ask to Allow (they are among the 114) and 527 from Deny to Ask (`env` in an inner line). Where it doesn't run, 57 go from Deny to Allow, such as `env -S "$(printf N '\') sudo id"`, which is `$(foo) sudo id`. The older lists, round 12's neighbours and the generated list of round 12 (66,889 lines) don't change at all.

**The price** is row 14: a substitution with a blank in a text in an inner line asks. The words of an inner line have lost the outer quotes, and keeping them would mean a mark on every character of every word.

## Review round 12
All three findings hold and are fixed: every line of the review is Deny or Ask. Each was a kind, not a line, so I looked for the rest of it.

**Findings 1 and 3: a program's name.** `program_of` in `shell.rs` gives it: what the substitution names, else the word as written. These places of the `env` reading compare a word with a program or a wrapper, and all ask there now:

| Place | Compares with | Before |
| --- | --- | --- |
| `env_reads_more` | `env` (also `"$(which env)"`) | resolved, with code of its own |
| `read_env_argv`, the loop: `any_env`, a second `env`, `wrapped`, `takes_no_path`, `unsure`, `find` | `env`, every wrapper, `flock`, `script`, `find` | resolved, with code of its own |
| `read_env_argv`, `carried` | `flock`, `script` | **as written (finding 1)** |
| `may_be_taken` | every wrapper | **as written (finding 3)** |
| `pass_wrapper`, the word that may be a value or the command | `find`, every wrapper | **as written.** No line depends on it: a wrapper with such a word asks already. Fixed so that it can't start to |

Other places that need no change:
- `folders_are_known` looks only at words before the first `$` or backtick, so there is no substitution in them.
- `unwrap_reading_steps` and `expand_unknown_words` are `dev`'s and resolve the name themselves. `"$(which sudo)"` as the command is found there, in all three readings.
- `unknown_tok_dangerous` in `deny.rs`, with `STDIN_SCRIPTS`, takes any word with a `$` or a backtick for dangerous.

**Finding 2: the blanks.** `is_env_blank` is the one place: `split_env_text`, `is_a_text` (was `TEXT`), `empty_vars` and `may_be_number` use it. `may_be_split` looks for no blank, only for a `-S`. `is_a_text` counts a quote too: `${B}S"/usr/bin/\"sudo\"" id` passed before.

| Build | Splits at | Source |
| --- | --- | --- |
| GNU 9.0 and later | blank, `\t \n \v \f \r` | `C_ISSPACE_CHARS` in `env.c`, read at 9.0, 9.1, 9.4 and today's |
| **GNU 8.30 to 8.32** (Ubuntu 20.04 and 22.04, Debian 10 and 11, RHEL 8 and 9; the systems are from memory) | **blank and `\t` only** | `env.c`, read at 8.30, 8.31 and 8.32 |
| FreeBSD | `isspace`: the same six | `envopts.c`. Its `env` sets no locale |
| Apple | the same six | The file is the same as FreeBSD's. I ran all six here, and `0x85`, `0xa0`, `0x1c` and `0x1f` don't split |

**What I found beside the three.** All three were Allow on `dev` and in every round:
- **A substitution without quotes in a text.** `env -S "-u N $(which sudo) id"` and `env -S "\${A} $(which nohup) \${V}/tmp sudo id"` were cut at the blank in `$(which sudo)`. So was `env -S '${A} --s "$(which sudo)" id'`, where the quotes are gone in the inner text. A `$(…)` outside `'…'` is one word now: the shell runs it before `env` reads the text, and `env` refuses one that is left (run here, and the same in GNU's source). This file said "that is safe", and it wasn't: the end of the `$(…)` was found by counting parentheses, and backticks were cut at the blank. Round 13 mends both.
- **GNU 8.30 to 8.32.** With a real `\r` between them, `env -S '-u N\rmake sudo id'` runs `sudo` there. Such a text asks now (`older_gnu_differs`, row 15). This is a commit of its own, `98e87c59`, and can be taken out alone.
- **A quote behind a variable,** as above.

**What I decided against the review's text:** it counts any second variable. I count variables in a row as one, so `${A}${B} make` and `${ROOT}${SUFFIX}/bin/tool` still pass. A value for the two that runs something is one for `${X}` too, which is accepted in D-P019. Without this, 363 lines of two older lists with `${A}${B}` would ask that pass now.

**Neighbours,** each judged with the code of `dev`, round 10 (`971b9c9b`), round 11 (`69ed0984`) and now. The numbers are Allow under Full Access. The forms are the plain name, `/usr/bin/x`, `$(which x)`, `$(command -v x)`, `$(type -p x)`, `$(whence x)`, `$(echo x)`, both with backticks, `$(brew --prefix)/bin/x` and `$(which /usr/bin/x)`, each in `'…'` and in `"…"`:

| Lines | Count | `dev` | Round 10 | Round 11 | Round 12 |
| --- | --- | --- | --- | --- | --- |
| Finding 1: `script` and `flock` by 11 forms, 9 beginnings and 7 options | 2,772 | 1,732 | 288 | 560 | 0 |
| Finding 2: 15 texts by ten ways to write the six blanks, and 14 with a second variable or a quote | 328 | 324 | 296 | 188 | 0 |
| Finding 3: 29 wrappers by 11 forms and 5 commands behind `${A}`, also behind `"$(which env)"` | 6,380 | 6,320 | 3,740 | 2,984 | 968 |
| `sudo` itself by 11 forms, in 21 places | 462 | 224 | 48 | 32 | 32 |

- **The 968** have the same verdict with the plain name, and none runs a blocked command: without `timeout`, `chroot`, `chrt` or `taskset` its operand is the command (`5`, `/`, `1`), and without `nice` or `ionice` its option stops `env`.
- **The 32** are `${A} x sudo id` (D-P019) and `nohup ${V}/x sudo id` (an argument).
- **A substituted name never gets a weaker verdict than the plain one** in these lines. With `$(echo sudo)` 30 are stricter, by `dev`'s own rule for the output.

**The generated list** has substituted names (with and without quotes), the six blanks, a second variable and `script` now:

| Rows where a blocked command runs | `dev` | Round 9 | Round 10 | Round 11 | Round 12 |
| --- | --- | --- | --- | --- | --- |
| 7,072 of 17,698, of them Allow | 6,324 | 1,647 | 1,411 | 805 | 174 |
| 15,434 of 44,230, of them Allow | 13,549 | 4,041 | 3,209 | 2,502 | 353 |

All but 16 and 24 of the last column are the two kinds of D-P019 (`A=-u` takes a plain word, or a whole `${B}` is `-S`). I read those 40. In four a whole `${B}` is a `--split-string`, the same kind. In the other 36 my script is wrong: it takes `flock l "sudo id"` for `sudo`, but `flock` looks for a program with that whole name.

**Nothing got weaker** in any list, against `dev` or round 11. Against round 11 no line of the older lists changes at all, ordinary or hostile (38,323 lines).

## Review round 11
All four findings hold. **The third reading works,** so the plain rule isn't needed.

**The reading** (`EnvRead::Taken`). A whole `${A}` in the place of an option is dropped together with the next word, and all the rest is read by the ordinary rules. It runs after `Kept` and `Unset`, and only when the next word matters (`may_be_taken`): an option, a `--`, an empty word, a word with a `=` or a variable, or a wrapper.
- **Gone:** `took`, `may_take`, `takes_the_next`, `holds_a_text`, `shifted_value!`, `is_an_option_of_env`, `one_word` and both checks at a `--` and an assignment.
- **`unsure |= took` isn't needed** for finding 2: in `Taken`, `nohup` is gone and `${V}/tmp` is judged as what stands behind `env -u nohup`.
- **Two `${A}`, or a second `env`:** only the first is a `-u`. What another one may do is doubt, as before. There are never more than three readings.
- **A `${A}` that `Kept` stops at** is the command there. `Unset` always follows, and that one sees whether `Taken` must.
- **The budget:** the lines with an `env -S` wait in a queue (`env_texts`), and a later reading goes to its end. So every line has its first readings before any has its third. The reserve's last step does the same.

**The review's lines,** all measured in Full Access:

| Finding | Deny | Ask |
| --- | --- | --- |
| 1 | `${A} -- --sp${B} "rm -rf /"`, `${A} B=1 --sp${B} "rm -rf /"` | `${A} -- -${B} "rm -rf /"`, `${A} -- -i${B} "rm -rf /"`, `${A} -- -${B}"sudo id"`, `${A} B=1 -${B} "rm -rf /"` |
| 2 | `${A} nohup ${V}/tmp sudo id`, also with `nice`, `command -v`, `busybox`, `timeout`, `xargs`, and `${A} -u -u nohup ${V}/tmp sudo id` | `${A} nohup ${V}/tmp s${U}do id`, `${A} nohup ${V}/tmp env -${X} "rm -rf /"` |
| 3 | `${A} -u -S "" sudo id`, `… rm -rf /`, `${A} -u --split-string "" sudo id`, `${A} -u ${B} "" sudo id`, `env -S '${A} -u -S' "" sudo id` | `${A} -u -S "" -u -q env -${X} "rm -rf /"` |
| 4 | | `${A} -u ${B}S"sudo id"`, `${B}Ssudo\\_id`, `${B}="rm -rf /"`, `${B}nset -q env -${X} "rm -rf /"`, `${B}n -q …`, `${B}split-string "rm -rf /"` |

**A neighbour of finding 4 that `dev` allows too,** also without a `${A}`: `env -S '${B}S"rm -rf /etc"'` and `${B}="rm -rf /etc"`. The `/` in the text made it look like a path. A word with more words behind its variable asks now, unless a `/` comes first (`"${D}/a b"`).

**Newly denied** (Allow on `dev` and in round 10): `${A} -u sudo id`, `${A} -Smake sudo id`, `${A} "" sudo id`. All run `sudo id` with `A=-u`. `${A} -u s${U}do id` asks. An argument that only looks like a command is denied with them, see "Newly denied" at the top.

**`java` behind `time` and `xargs` passes now.** There was no reason to ask. `${JAVA_HOME}/bin/java` may be an option there (`time -o/bin/java`), and then `-jar` is one more option of `time`. The check took `-jar` for a word that hides a command, since it has more than one letter. But of all wrappers only `flock` and `script` take a command in an option. So the options right behind `${V}/x` are left out of that check, up to the first other word, for `time`, `xargs`, `exec`, `stdbuf`, `caffeinate` and `sandbox-exec`. An option with a text in it (`-c "a b"` in one word) still asks, and so does every blocked name behind the options.

**Every kind that went from Ask to Allow** between round 10 and round 11. No line of my lists went from Deny to Allow. 12 rows of the generated list went from Deny to Ask, such as `${A} -- -S ${V}/tmp sudo id`: a variable that a `-S` splits again asks, as it does without `${A}`.

| Kind | Example | Why no value runs a blocked command |
| --- | --- | --- |
| A whole `${A}`, then an option that no `env` knows | `${PYTHON} -m pytest ${T}/a.py`, `${NODE} --inspect ${D}/x.js`, `${A} -q -q=1 node ${D}/x.js` | Empty: `env` stops at the option. As `-u`: the next word is the command, or an option that stops `env` too |
| `${A}`, options in pairs, then such an option | `${A} -u -u -q node ${D}/x.js`, `${A} -u -S -q env -${X} "rm -rf /"` | In both readings `-q` stops `env`, or is a value and the plain program behind it is the command |
| `${A}`, then a `--` or an assignment, then an option | `${GREP} -- -v ${D}/x`, `${MAKE} V=1 -i ${D}/x`, `${A} -u B=1 -q=1 node ${D}/x.js` | Empty: `-v` is the command, and no program has that name. As `-u`: `-v` is an option, and `${D}/x` or `node` the command |
| `${A}`, then a text of plain words | `${SORT} -u -S2G ${D}/x`, `${A} -S "make B=1" node ${D}/x.js` | The text is a program with arguments, or a value |
| `${V}/x` with plain options behind a wrapper that may take it for one | `time ${V}/bin/java -jar x.jar`, `nohup xargs ${V}/x -jar x.jar` | The options are the program's or the wrapper's own, and none of them takes a command |

**A generated list for this design** (a scratch script, not in the repo). It makes rows of 1 to 5 words behind `${A}`, from the words that you named, with a blocked command at the end. It works out what GNU's and what FreeBSD's and macOS's `env` run, for `A` empty and `A=-u` and some values of the other variables, by a model of its own. It takes about a second, and the gate about six more.

| Rows where a blocked command runs | `dev` | Round 9 | Round 10 | Round 11 |
| --- | --- | --- | --- | --- |
| 5,127 of 13,206, of them Allow | 4,315 | 697 | 552 | 137 |

After that I added words to the script: 5,553 rows run one now, and 145 are Allow. Two more runs of 101,206 rows (34,301 and 34,151 that run one) have 805 and 825. I sorted these by the word behind `${A}`, and all are of two kinds, both accepted in D-P019: `A=-u` takes a plain word (`${A} make sudo id`, `${A} x sudo id`), or a whole `${B}` is a `-S` before `"sudo id"`.

## Review round 10
All three findings hold. Two of them were lines that asked too much.

**1. A row of options behind `${A}`.** With `A=-u` the options may pair up one word later than without it: `${A} -u -u -q` is `(-u -u) (-u -q)`. Round 10 followed this with a set of checks. Round 11 replaces them with a reading of its own (above).

**2. `${V}/bin/java` behind a wrapper.** The review's list of wrappers that may take it for an option is too short, so I wrote the list of safe ones (`takes_no_path`). Any other wrapper asks, also one added later.
- **Safe:** `nohup`, `nice`, `ionice`, `timeout`, `chroot`, `chrt`, `taskset`, `setsid`, `arch`, `command`, `builtin`, `busybox`, `toybox`, `unbuffer`. They take no option there, none with a value, or only a number. `env` is read by its own rules, so there `${V}/x` may still be an assignment.
- **Not safe** (but since round 11 plain options behind `${V}/x` pass there too)**:** `xargs` (`-I/x`), `time` (`-o/x`), `exec`, `sandbox-exec`, `script`, and, unlike in the review, **`stdbuf` and `caffeinate`**: on this Mac `stdbuf -o/x echo hi` and `caffeinate -t1/x echo hi` print `hi`. `flock` stays here in doubt.
- **Run here** with a harmless `echo`, and refused: `nohup`, `nice`, `command -p` and all options of `arch` with a path attached. `timeout`, `setsid`, `chrt`, `taskset`, `ionice`, `busybox`, `toybox` and `unbuffer` aren't on this Mac: for them I go by what I know of their options. I didn't run `chroot`.
- **With several wrappers** the last one counts:

| Line, with `sudo id` or `s${U}do id` behind it | Answer |
| --- | --- |
| `nohup xargs ${V}/x` | Ask |
| `xargs nohup ${V}/x` | Allow |
| `nohup env ${V}/x` | Deny, or Ask with the variable: `V` may be `A=` |
| `timeout ${T} ${V}/x` | Deny, or Allow with the variable. The deny is from the reading with `T` empty and is stricter than needed |
| `xargs -i nohup ${V}/x`, `stdbuf -o ${M} nohup ${V}/x` | Ask: `nohup` may be the option's value |
| `flock l nohup ${V}/x sh -c "s${U}do id"` | Ask |

- **A number** (`timeout ${T}`, `nice -n ${N}`): `${V}/x` can't be taken for the number or a signal, as neither has a `/`. So these lines pass too.

**3. `-j${J}` behind `A=1 ${MAKE}` or `-- ${MAKE}`** passes. The review's arm is right in all paths I tried: behind it the reading is always in doubt, since `reads_on` is only set after a first `moves!`. `A=1 ${MAKE} -j${J} sudo id` is denied and `A=1 ${MAKE} -j${J} s${U}do id` asks. One change to it: the whole word must have no `/`, not only the part before the variable, or `A=1 ${MAKE} -j${J}/s${U}do id` would pass.

**Every kind that went from Ask to Allow** between round 9 and round 10, all still true. Those of round 11 are in its section. No line went from Deny to anything weaker:

| Kind | Example | Why no value runs a blocked command |
| --- | --- | --- |
| `${V}/x` behind a safe wrapper, with any words behind it, blocked ones too | `nohup ${V}/x -jar x.jar`, `nohup ${V}/x sudo id`, `nice -n 5 ${V}/x s${U}do id` | The words are arguments of `${V}/x`, or the wrapper refuses the line. The shell's `nohup $V/x sudo id` passes as well (D-P019) |
| The same behind `nice -n ${N}`, `timeout ${T}` or `timeout -v ${T}` | `timeout ${T} ${V}/x s${U}do id` | Without its number the wrapper stops at `${V}/x`. A blocked command written out is still denied |
| The same behind an unsafe wrapper with all its values, then a safe one | `xargs nohup ${V}/x sudo id`, `stdbuf -oL nohup ${V}/x -jar x.jar` | The safe one is the last |
| `${V}/x` behind an `env` that a wrapper runs | `nohup env ${V}/x -jar x.jar`, `xargs env ${V}/x 5 sudo id`, `nohup env ${V}/x sh -c "s${U}do id"` | Judged as without the wrapper: `env -S '${V}/x …'` and `env -S 'sh -c "s${U}do id"'` pass on `dev` and in round 9 too (D-P003, D-P019) |
| An option with a variable behind `${M}` or `${V}/x`, when an assignment or a `--` stands before | `A=1 ${MAKE} -j${J} install`, `-- ${MAKE} -j${J}`, `${M} B=1 -j${J} install`, `nohup env A=1 ${T}/make -j${J} all -k` | It is an argument, an assignment, or the name of a program that starts with `-`. The words behind it are in doubt |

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
| blank, tab, newline, `\v \f \r` characters | ends a word; but the last four ask between two words | run | same since 9.0; 8.30 to 8.32 split at a blank and a tab only |
| `$(…)`, `` `…` ``, `$((…))`, `${X:-…}` that the shell runs | part of the word, whole, in any quotes of `env`'s: the shell has run it before | run | source |
| the same behind a `\` | as above, but asks: the output may start with anything | `\N` refused (run) | source |
| `$$` that the shell runs | a number, also behind a `\`; a `(` or `{` behind it is plain | run | source |
| `$(…)` that the shell leaves | plain in `'…'` and behind a `\`; else one word | refuses it (run) | same |
| `` ` `` that the shell leaves | a plain sign | run | source |
| `'…'` | all kept but `\'` and `\\` | source | same |
| `"…"` | blanks kept, escapes read | run | same |
| `\_` | ends a word; a blank inside `"…"` | run | same |
| `\t \n \r \f \v` | that character, in the word | source | same |
| `\c`; `#` where a word starts | ends the text | run | same |
| `\#`, `\$`, `\"`, `\'`, `\\` | that character | run (`\#`) | same |
| `\` and a blank | the blank, in the word | run | refuses it |
| other escapes, a last `\`, an open quote | the `\` dropped, or read up to the end | refuses them (run for `\q`, last `\`) | refuses them |
| `${NAME}` | the value, not split again unless a later `-S` holds it | run | same |
| `$NAME`, `${NAME:-x}` that the shell leaves | as written; an unknown variable | refuses them | refuses them |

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
**Round 14**, in Full Access and Home, at `b321900c` (the last code commit): no line is weaker than on `dev`. None of the 66,889 lines of the older lists and none of round 13's 100,598 changes against round 13. The new lines are in "Review round 14".

**Round 13**, in Full Access and Home, at `902475bb`: no line is weaker than on `dev`. None of the 38,323 older lines, of round 12's 13,132 neighbours and of the 15,434 generated ones changes against round 12, so the numbers below still hold. The new lines are in "Review round 13".

**Round 12**, in Full Access and Home, at `98e87c59` (the last code commit): no line is weaker than on `dev`, and none of the 38,323 lines of round 11's table and the lists behind it changes against round 11. So the numbers against `dev` below still hold. The new lines are in "Review round 12".

**Round 11**, in Full Access and Home, at `532e5e53` (the last code commit). The numbers are Full Access. No line is weaker than on `dev`:

| Lines | Against `dev` (`bc0fc0c6`) | Against round 9 (`21e36ef4`) | Against round 10 (`971b9c9b`) |
| --- | --- | --- | --- |
| 1,247 and 552 ordinary (lists 1 and 2) | none newly denied, 150 and 196 newly ask | no change | no change |
| 513 and 420 ordinary (lists 3 and 4) | none newly denied, 115 and 90 newly ask | 126 Ask to Allow, 1 Allow to Ask | 10 Ask to Allow, 1 Allow to Ask |
| 648 ordinary (list 5, new) | none newly denied, 338 newly ask | 62 Ask to Allow, 11 Allow to Ask | 46 Ask to Allow, 11 Allow to Ask |
| 1,836 for finding 1 of round 10 | 276 Allow to Deny, 596 Allow to Ask, 24 Ask to Deny | 12 Ask to Allow, 24 Allow to Deny, 222 Allow to Ask | 132 Ask to Allow, 8 Allow to Deny, 24 Allow to Ask |
| 10,403 for findings 2 and 3 of round 10 and for two wrappers | 1,328 Allow to Deny, 5,513 Allow to Ask | 1,449 Ask to Allow | 49 Ask to Allow, 1 Allow to Deny, 7 Allow to Ask |
| 7,612 from earlier rounds | 1,497 Allow to Deny, 2,837 Allow to Ask, 64 Ask to Deny | 165 Ask to Allow, 17 Allow to Deny, 31 Allow to Ask | 22 Ask to Allow, 1 Allow to Deny, 3 Allow to Ask |
| 5,940 with a wrapper, `${V}/x` and its options (new) | 162 Allow to Deny, 3,134 Allow to Ask | not compared | 243 Ask to Allow (`-jar`, `-csudo`, `-Ssudo` behind the program) |
| 9,152 more of these, also with a whole `${V}` (new) | 1,773 Allow to Deny, 3,832 Allow to Ask | 337 Ask to Allow | 128 Ask to Allow, 1 Deny to Ask (`time env ${V} -- -S x sudo id`) |

Each change from Ask to Allow is of a kind in "Review round 11", or of round 10's. I sorted them by their options and looked at those that didn't fit at once.

**Round 10**, in Full Access and Home, at `b88baf9d` (the last code commit). The numbers are Full Access:

| Lines | Against `dev` (`bc0fc0c6`) | Against round 9 (`21e36ef4`) |
| --- | --- | --- |
| 1,247 and 552 ordinary (lists 1 and 2) | none weaker, none newly denied, 150 and 196 newly ask | no change |
| 513 ordinary (list 3) | none weaker, none newly denied, 119 newly ask | 104 Ask to Allow |
| 420 ordinary (list 4, new) | none weaker, none newly denied, 95 newly ask | 12 Ask to Allow |
| 1,836 for finding 1 (6 beginnings by 51 rows of options by 6 commands) | none weaker | 16 Allow to Deny, 318 Allow to Ask, 4 Ask to Deny |
| 5,390 for finding 2 (wrappers by forms of the variable by 11 commands) | none weaker | 747 Ask to Allow |
| 2,205 for two wrappers (45 by 7 by 7 commands) | none weaker | 488 Ask to Allow |
| 2,808 for finding 3 | none weaker | 171 Ask to Allow |
| 7,354 from earlier rounds (hidden commands, pipes, `--unset`, `${HOME}`, finding 2 of round 9) | none weaker | 115 Ask to Allow |
| 121 from the top of this file | not compared; each as written there | not compared |

Each change from Ask to Allow is of a kind in "Review round 10". I sorted them by wrapper and by command, and looked at the lines that didn't fit at once.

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
- Each text is charged before it is split, and splitting is linear. Up to round 14 that was wrong for many open `$(` in `'…'`. Now each scan either takes what it read, or isn't started again (`no_end`, `no_close`); the seven new kinds of line in the cost test cover them. A text inside another one is shorter than it. For `n` texts nested with quotes the line needs about `2^n` bytes, so a line is read a few times at most. Glued ones (`-S-S-S…`) are read in one go (`glued_splits`).
- A row of wrappers is read with one cursor, so its cost grows with the line. So does a row of dashes since round 7.
- The second reading starts only after `dev`'s own has recorded its hits, so it can't take their budget. What it spends is charged to the call.
- **The third reading** costs what each of the other two does. For `env -S '${A} -u x.py'` and 130 file names each takes about 390,000 units, so such a call costs 1,663,000 now, and 1,274,000 without the third. It asks from about 140 names on, not 200. Lines without such a `${A}` cost what they did.
- The look at whether any line needs it has a separate budget with the normal limits. A call with no such line isn't charged for it, so it does up to two passes over its words that the call's budget doesn't show.
- In units, for one `env -S` line with 500 words or 5,000 blanks (a call has 16,777,216). Measured in round 0, not again:

| Line | `dev`'s reading | New reading, each time |
| --- | --- | --- |
| nested, plain words | 4,371,020 | 799,406 |
| one text, quoted words | 1,284,706 | 815,998 |
| nested, 500 `nice` | 10,612,257 | 933,844 |
| one quoted word of 10,000 bytes | 7,712,282 | 4,707,464 |

## Tests, and the change that makes each fail
I made each change, saw the test fail, and put the code back. The number is the round in which I tried it; (P) is D-P019. In this round I tried only those with (14): 30 changes, with switches in a copy of the source outside the branch. 29 fail a test; the other one was a rule that changed nothing (a `[` behind `$$`), so I took it out. The rule for a plain `$` in front came after that run: without it, its lines were Allow in the build before. One change of round 12 fails no test: `pass_wrapper` comparing the word as written (see "Review round 12").

In `tests/issue109_nested_env.rs` (real gate, every preset, Full Access asked directly):

| Test | Change |
| --- | --- |
| `every_rule_holds_behind_nested_texts`, `the_forms_of_the_issue_are_denied`, `the_text_is_found_wherever_it_stands` | (0) `check_command_noting_cd` never calls `check_env_text`; or `any_flag_value_device` without its new part. (1) The first also when the 7th step of `check_in_steps` reads as before; the last also when a lone `-` ends the options |
| `the_text_is_read_as_env_reads_it` | (0) no arm for `\_` in `split_env_text`; or no `EnvRead::Unset` in `check_env_text` |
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
| `a_variable_may_shift_a_row_of_options` | (11) Each alone: no `Taken`; or an option, or a word with a `=`, isn't one that it may take. (The changes of round 10 were to code that is gone) |
| `a_variable_may_take_the_next_word` (partly generated) | (11) Each alone: no `Taken`; an option, an empty word, a word with a `=`, or a wrapper isn't one that it may take; or a text behind a variable is a path |
| `a_text_behind_a_variable_is_no_path` | (11) Each alone: no `Taken`; a text behind a variable is a path; or it isn't one behind a `/` either |
| `every_blank_makes_a_text_behind_a_variable` | (12) Each alone: `\v \f \r` aren't blanks there; a quote doesn't count; a second variable doesn't; a `$(…)` doesn't; or variables in a row are two values |
| `a_substituted_name_is_the_name_in_every_reading` | (12) The name as written, each alone: in `may_be_taken`, in `carried`, in the loop of `read_env_argv`, or in `env_reads_more`; or a `$(…)` is cut at its blank |
| `a_substitution_in_a_text_is_one_word` | (13) Each alone: a backtick is a plain sign always; `'…'` isn't looked at; a `${NAME}` counts as a plain sign; a plain word asks where it isn't clear; or a `$(…)` that `env` refuses is cut. (12) a `$(…)` is cut at its blank |
| `a_parameter_in_a_text_ends_where_the_shell_ends_it` | (14) Each alone: `$$` is no pair; a `$$(` is sure; a third `$` isn't looked at; a `{` isn't; a `{NAME}` counts too; every parameter counts as ending in a `$`; `$#$` isn't known; no `$$` inside a run or a `${…}`; nothing of zsh's, or only one part, or also with `Runs::None`; or one of these isn't noted by the lexer: a `$` before a `\` and a newline, zsh's forms that run, zsh's forms that are plain, a `$$` before a closing quote; or a `\` before a `$$` asks |
| `a_substitution_in_a_text_ends_where_the_shell_ends_it` | (13) Each alone: the first `)` or `}` ends it; an end that isn't found doesn't ask; an unclear one isn't noted; no rule for `case`, `$[`, `<(`, or a `'` in a `${…}`; an inner line, `find -exec` or a `<(…)` is like the line itself; both kinds of quotes count as all or as none; or one of these isn't noted: `${X:-…}`, `$[`, a backtick in backticks, a `$` before a closing quote |
| `a_blank_that_older_builds_keep_asks` | (13) Each alone: a blank behind a last option is dropped; or one behind any last word counts. (12) older GNU isn't looked at |
| `a_program_in_a_folder_is_no_option_of_most_wrappers` | (11) Each alone: the options behind `${V}/x` still count; they don't behind `flock`, behind a whole `${V}`, or behind a value of the wrapper's either; or one with a text in it doesn't. (10) Each alone: every wrapper is safe; none is; `env` isn't; a whole `${X}` is taken for the command too; `nice` may take a path; a path counts as a number, or as a signal; `flock` and `script` don't count before a safe wrapper; or a safe wrapper's name is never the value of the one before it |
| `an_option_behind_a_variable_command_is_its_own` | (10) Each alone: no such rule; it holds for a word with a `/` too; or also without a variable before it |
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
| `i109_what_the_shell_runs_is_no_text_of_env` | (14) The same ones in the splitting, and each alone: no `g` or `w` before a modifier; no `W` or `F`; no digits behind one; a `(` or `{` in a subscript doesn't count; a `$` in one does; one without an end asks; a comment in a plain `${…}` asks. (13) Each alone: a backtick is plain; the first `)` ends it; no rule for a comment, a here-doc, `$'…'`, a word that goes on in the next line, `case`, `$[` or `<(`; a `${X:-…}` in `'…'` isn't the shell's; a `'` in one is no doubt; a `\` before it isn't; an open `${` or `$(` isn't; and where it isn't clear: a plain word asks, the first backtick ends it, or a `${X:-a b}` is sure |
| `i109_a_text_is_split_as_env_splits_it` | (13) a `$(…)` that `env` refuses is cut. (12) Each alone: only blank, tab and newline split; or a `$(…)` is one word inside `'…'` too. (1) a folder is known anywhere in a word; (0) no arm for `\_`, or `\` and a blank ends a word |
| `i109_the_split_words_take_the_place_of_the_text` | (11) Each alone: no `Taken`; an empty word, an option, a `=`, a variable or a wrapper isn't a word that it may take; every word is; a `${A}` behind the end of the options counts; or `${A}/x` does. (9) The four rows of round 8, each alone: `--unset NAME` is no doubt; `--u` is doubt too; the folder of a path is emptied behind `env`; or a text for a shell counts as one path. (1) the reading goes on past the command. (6) `Kept` splits no text in doubt; or a variable that only a text shows isn't counted beside an unknown option. (5) in doubt a word is cut, written out or dropped |
| `i109_the_reserve_reads_nested_texts_too` | (11) no `Taken` there. (1) the 7th step of `check_in_steps` reads as before |
| `i109_the_cost_grows_with_the_line` (two more kinds of line in round 8: many `--unset A`, many `${B}/a;`; seven in round 14: open `$(`, `` ` `` and `${`, many `$$`, `$X[` and `$X:s,`) | (14) an open `$(` in `'…'` is looked for again. (7) round 6's `shell.rs`: a row of dashes costs four times as much when it is twice as long. (0) `glued_splits` reads nothing. (5) it isn't used in doubt behind the end of the options |
| `i109_the_new_reading_never_takes_the_budget_of_a_hit` | (0) `check_env_text` runs before `check_as_before` |
| `i109_the_third_reading_waits_for_the_others` | (11) Each alone: the next reading of a line goes to the front of the queue, in the call's own pass or in the reserve; or the reserve has no `Taken` |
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

With round 14's code and tests these passed: 41, 53, 41 and 41 tests, and clippy and `cargo fmt --check` were clean. So did `policy`, `m1_57_follow_ups`, `m1_gate_r3_tools` and the other four `adversarial_*` files that use `env -S` or ordinary lines: 389 tests in all. I didn't run the full suite or Linux.

**Size of round 14:** `shell.rs` is 105 lines longer (125 new, 20 gone), about half of them for zsh's subscripts and modifiers. `mod.rs` and `deny.rs` didn't change.

**Size of round 13:** `shell.rs` is 170 lines longer (233 new, 63 gone), most of them for `Runs`, `shell_run` and `misleads`. `mod.rs` and `deny.rs` didn't change. The round removes four rules but is no smaller for it: noting the quotes and asking at an unclear end is new.

**Size of round 12:** `shell.rs` is 68 lines longer (99 new, 31 gone), of them 26 for older GNU. `mod.rs` and `deny.rs` didn't change.

**Size before:** round 10 made `shell.rs` 145 lines longer. Round 11 makes it 49 shorter (75 new, 124 gone) and `mod.rs` 14 longer (58 new, 44 gone), so 35 lines less in all without the tests. About 20 of the new lines are not for the third reading: they are for `java` behind `time` and for the text behind a variable.

## Not covered, and doubts
- **`env --unset sudo id` and `env --C/ rm -rf tmp`** run the blocked command on macOS and are Allow under Full Access, on `dev` too: issue 134. So does `env --unset sudo env -S 'echo hi'`: the hidden word is the plain one behind `--unset`, and the text belongs to a later `env`. `env --unset NODE_OPTIONS env -S 'node x.js'` passes for the same reason.
- **`env -S '${A} make sudo id'`** is Allow, on `dev` too, and so is any other plain word for `make`. With `A=-u` it runs `sudo id`. The shell's `env $A make sudo id` is allowed as well. It follows from D-P019: a variable as the command passes, and `sudo` is an argument then.
- **A substitution whose output Atrium can't tell** is a plain word: `env -S '${A} "$(cmd)" ${V}/tmp sudo id'` is Allow, and so is `$(cmd) sudo id` without any `env`, on `dev` too. If `cmd` prints `nohup`, both can run `sudo`. In a text `env` splits the output again, see "What the output holds" in "Review round 13".
- **`dev` misreads a backslash in backticks**, without any `env`: ``x=`echo \'; sudo id \'` `` is Allow under Full Access, on `dev` too, and both shells run what stands for `sudo id` (tried with `echo`). `scan_backtick` drops the `\` before every character, but the shell only before `$`, `` ` `` and `\`. All readings use it, so I left it alone: issue 134.
- **`dev`'s lexer misreads `$$(`, `$${` and a `$` before a `\` and a newline**, without any `env`: `echo "$$("; sudo id; echo ")"`, `env -u "$$(" sudo id ")"` and `echo "$\⏎(sudo id)"` are Allow under Full Access, on `dev` too. With `printf` in the place of `sudo`, zsh, dash and ksh run the first two (this Mac's bash 3.2 reads on to the `)`), and bash and dash the last one. Only the texts of `env -S` are mended here. Issue 134 has the last one; the first two belong there as well.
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
