# issue109-nested-env review, round 10 (Neon)

## Verdict
**request changes** — Round 9 Finding 2 is closed for assignment-only words (`${A}/x`) and nothing is weaker than on `dev`, but auditing `reads_on`/`may_take` and the two D-P019 ordinary-line families turns up **three findings**:
1. `may_take` in `read_env_options` is cleared on the first separate-value option, so chained separate-value options (`-u -u`) behind a whole `${A}` drop `reads_on` to `false` and give `Allow` under Full Access to blocked commands executed on GNU, FreeBSD, and macOS `env`.
2. **Too much asked (D-P019):** `read_env_argv` puts a non-vanishing `${JAVA_HOME}/bin/java` at `command` into `movable` even behind wrappers that cannot take it as an option (`nohup`, `timeout 5`, `nice`, `nohup env`), making all 114 `nohup`/`timeout` lines in the third list Ask under Full Access.
3. **Too much asked (D-P019):** `read_env_options` hits `unknown_command_asks` on option-shaped words like `-j${J}` or `-Xmx${M}` behind `A=1 ${MAKE}` or `-- ${MAKE}` (when `ended == true`), making lines Ask under Full Access that pass without `A=1`/`--`.

## Findings

### 1. `may_take` is cleared on the first separate-value option, letting `reads_on` drop to `false` across `-u -u` and giving `Allow` under Full Access to blocked commands
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4391-L4393), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4505-L4506), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4661-L4668), and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4707-L4715).
- **Cases (all execute the blocked command on real GNU, FreeBSD, and Apple `env` with `A="-u"`, and all get `Allow` under Full Access):**
  - `env -S '${A} -u -u -q env -${X} "rm -rf /"'` (`A="-u"`, `X="S"` → `(-u -u) (-u -q)` → runs `rm -rf /`, `recursive-delete-outside-cwd`)
  - `env -S '${A} -u -iu -q env -${X} "rm -rf /"'` (same, clustered `-iu`)
  - `env -S '${A} -u -u -q flock l --command=s${U}do'` (`A="-u"`, `U="u"` → runs `flock l --command=sudo`, `privilege-escalation`)
  - `env -S '${A} -u -u -u B=1 -q=1 env -${X} "rm -rf /"'` (`A="-u"`, `X="S"` → `(-u -u) (-u -u) B=1 -q=1` → runs `rm -rf /`)
  - `env -S '${A} -u -u -u -- -q=1 env -${X} "rm -rf /"'` (same, with `--`)
  - `env -S '${A} -u -u -u B=1 --split-string=make sudo id'` (`A="-u"` → `(-u -u) (-u -u) B=1 --split-string=make` → runs `sudo id`, `privilege-escalation`)
  - `env -S '${A} --u --u -q env -${X} "rm -rf /"'` (`A="-u"`, `X="S"` on GNU `env` → runs `rm -rf /`)
- **Trace (`env -S '${A} -u -u -q env -${X} "rm -rf /"'`):**
  1. **Real `env` (`A="-u"`, `X="S"`):** Outer `-S` splits into `["-u", "-u", "-u", "-q", "env", "-S", "rm -rf /"]`. `env` unsets `"-u"` and `"-q"` and runs `env -S "rm -rf /"` → **`rm -rf /`**.
  2. **`EnvRead::Kept`:** `read_env_options` stops at `${A}` (`unknown_command_asks("${A}") == false`) → **`Allow`**.
  3. **`EnvRead::Unset`:**
     - `${A}` sets `reads_on = true`, `may_take = true`, and continues.
     - First `-u`: `equals = false`, `reads_on &= std::mem::take(&mut may_take) || equals` keeps `reads_on = true` and **clears `may_take = false`**; `value!()` pops the second `-u`.
     - `-q`: `equals = false`, `may_take = false` → **`reads_on` becomes `false`**. `unknown!("-q")` sets **`stopped = unset && !reads_on = true`**.
     - `-${X}`: `stopped == true` and `is_option("-${X}") == true` → `opaque` stays `false`, `empty_vars` empties `-${X}` to `"-"` → **`Allow`**.
  - On `env -S '${A} -u -u -u B=1 --split-string=make sudo id'`, the third `-u` drops `reads_on` to `false` before `--split-string=make`, so `split!` does not call `doubt!()` and stops at `make` → **`Allow`**.
  - *(Note: like `env -S '${A} -q flock l --command=s${U}do'` in [issue109_nested_env.rs](../../../crates/atrium-core/tests/issue109_nested_env.rs#L1205), these require `A="-u"` and the bare shell forms without outer `env -S` are allowed on `dev`; however, `may_take` was added specifically for `A="-u"` taking the next option, and loses the 1-word parity shift as soon as `-u` takes another `-u`.)*
- **Fix:** Save `let took = std::mem::take(&mut may_take); reads_on &= took || equals;` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4506), and when `value!()` returns `Some(v)` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4662) and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4707), keep `may_take` alive if the consumed value could itself be a separate-value option:
  ```rust
  if took && v.starts_with('-') && !v.contains('=') {
      may_take = true;
  }
  ```
  Ordinary lines (`${CC} -v -O2 -o ${OUT}/x x.c`, `${A} -u B -q ${D}/x`) are unaffected (`-v` takes no value; `"B"` does not start with `'-'`), while all chained cases above ask or deny.

### 2. Too much asked (D-P019): `read_env_argv` treats `${JAVA_HOME}/bin/java` as movable behind wrappers that cannot take it as an option (`nohup`, `timeout 5`, `nice`, `nohup env`)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3952-L3987), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4024-L4074), [issue109_nested_env.rs](../../../crates/atrium-core/tests/issue109_nested_env.rs#L317-L326), and [issue109-nested-env.md](../../../docs/agents/handoffs/issue109-nested-env.md#L72).
- **Cases (all Ask under Full Access today, though `env -S 'nohup ${VENV}/bin/python x.py'` passes):**
  - `env -S 'nohup ${JAVA_HOME}/bin/java -jar x.jar'`
  - `env -S 'timeout 5 ${JAVA_HOME}/bin/java -jar x.jar'`
  - `env -S 'nice -n 5 ${JAVA_HOME}/bin/java -jar x.jar'`
  - `env -S 'nohup env ${JAVA_HOME}/bin/java -jar x.jar'`
- **Trace (`env -S 'nohup ${JAVA_HOME}/bin/java -jar x.jar'`):**
  - `out = ["env", "nohup", "\u{FDD0}JAVA_HOME\u{FDD2}/bin/java", "-jar", "x.jar"]`, `from = 2`, `command = 2`.
  - `own_words = 2..3` includes `command`, and `movable` matches `out[2].starts_with(VAR)` → `first = Some(2)`.
  - `note_left_out` records `["env", "-jar", "x.jar"]`. In `deny.rs`, `unknown_words_could_be_dangerous` calls `could_hide_a_command("-jar")` → `option_could_hide_a_command("-jar")` → `true` (every short option with >1 letter, `--opt=val`, or `/path` triggers Ask).
  - For `env -S 'nohup env ${JAVA_HOME}/bin/java -jar x.jar'`, `wrapped = Some(2)` was set at `nohup`, so `read_env_argv` still flags `command = 3` even though `read_env_options` already checked the inner `env`.
- **Why no real value can hide a command here:**
  - `env -S` does not word-split `${JAVA_HOME}`, and `!vanishes` + `!unknown_command_asks` guarantees the word contains `/` followed by a non-empty name after the last variable (`/bin/java`). It can never vanish, never be `--`, never be a flag cluster, and never be a number/signal/duration/size.
  - `nohup` (`NO_OPTS`), `builtin`, `busybox`, `toybox`, and shell keywords take no options; `timeout`, `chroot`, `chrt`, and `taskset` stop option parsing at their operand (`5`); `command`, `setsid`, and `unbuffer` take only flags; `nice`, `ionice`, `stdbuf`, and `caffeinate` take only numeric/size option values; `flock` after `FILE` takes only numeric `-w`/`-E` (and `-c/bin/java` runs `/bin/java`, rejecting extra args); `env` is already handled by `read_env_options`.
  - Only **`xargs`**, **`time`**, **`exec`**, **`sandbox-exec`**, and **`script`** still parse an option at `command` that accepts an attached string/path value containing `/` (e.g., `xargs -I/bin/python rm -rf /`, `time -o/x sudo id`, `exec -a/x sudo id`, `script /tmp/f -O/x sudo id`, `sandbox-exec -f/x sudo id`).
  - Conversely, a **whole** variable (`vanishes(&out[command]) == true`) **must** stay in `movable` even behind `nohup`/`timeout 5`: with `X=""`, `env -S 'nohup ${X} r${Y} -rf /'` runs `rm -rf /` (`Y="m"`) and `env -S 'nohup ${X} sh "-cr${Y} -rf /"'` runs `sh -crm -rf /`.
- **Smallest fix:** In `read_env_argv` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3952-L3987)), track `let mut command_may_be_opt = false;`:
  - on `b == "env"`: set `command_may_be_opt = false;`
  - on `unwraps(&b)`: set `command_may_be_opt = matches!(b.as_str(), "xargs" | "time" | "exec" | "sandbox-exec" | "script");`
  And narrow `movable` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4035-L4037):
  ```rust
  let mut movable = filled()
      .filter(|&k| {
          (out[k].starts_with(VAR)
              && (k < command || command_may_be_opt || vanishes(&out[k])))
              || (is_option(&out[k]) && !out[k].contains('='))
      })
      .peekable();
  ```
  Keep `env -S 'xargs ${V}/bin/python rm -rf /'` (and `time`/`exec`/`script`/`sandbox-exec`, plus `nohup ${X} r${Y} -rf /` and `nohup ${X} sh "-cr${Y} -rf /"`) as `ASK`, update the three non-option-taking wrapper rows in [issue109_nested_env.rs](../../../crates/atrium-core/tests/issue109_nested_env.rs#L320-L324), add the `nohup`/`timeout 5`/`nohup env` `java -jar` cases to `full_access_allows`, and update the table row at [issue109-nested-env.md](../../../docs/agents/handoffs/issue109-nested-env.md#L72).

### 3. Too much asked (D-P019): `read_env_options` asks on option-shaped words with variables behind `A=1` or `--` and a variable command (`env -S 'A=1 ${MAKE} -j${J}'`)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4512-L4540) and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4551-L4559).
- **Cases (all Ask under Full Access today, though the identical commands without `A=1`/`--` pass):**
  - `env -S 'A=1 ${MAKE} -j${J}'` (compare `env -S '${MAKE} -j${J}'` → `Allow`)
  - `env -S 'A=1 ${JAVA_HOME}/bin/java -Xmx${M} -jar x.jar'` (compare `env -S '${JAVA_HOME}/bin/java -Xmx${M} -jar x.jar'` → `Allow`)
  - `env -S '-- ${MAKE} -j${J}'`
  - `env -S '-- ${JAVA_HOME}/bin/java -Xmx${M} -jar x.jar'`
- **Trace (`env -S 'A=1 ${MAKE} -j${J}'`):**
  1. **`EnvRead::Kept`:** `A=1` sets `ended = true`; `${MAKE}` stops with `unknown_command_asks("${MAKE}") == false` → `Allow`.
  2. **`EnvRead::Unset`:**
     - `A=1` sets `ended = true`, `assigned = true`.
     - `${MAKE}` has `passed = true`, sets `state.moved = true`, `reads_on = true`, `may_take = true`, and continues.
     - `-j${J}` has `before = "-j"`. Because `ended == true`, `let option = !ended && before.starts_with('-')` is `false`. Line 4539 falls into `_ => unknown_command_asks("-j${J}")` → `true` (`opaque = true` → **Ask**), whereas without `A=1`, `option == true` and `stops == true` kept `opaque = false`.
- **Why no real value hides a command here (and why words behind `-j${J}` stay protected):**
  - `A=1` (or `--`) already ended `env`'s option parsing in every build (GNU, FreeBSD, macOS), so `-j${J}` (even `-S${J}`) is never an option of `env`.
  - If `MAKE` is a command, `-j${J}` is its argument (D-P019). If `MAKE` is empty or an assignment, `-j${J}` is either an assignment (if `J` contains `'='`) or a command name starting with `"-j"` (no always-blocked command starts with `'-'`; requiring `!before.contains('/')` excludes `-f/s${U}do`, and `!w.contains(VAR_AGAIN)` keeps nested `-S` splits asking).
  - Crucially, `reads_on == true` is only ever set right after `moves!()` sets `state.moved = true` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4552-L4557)), so on `-j${J}`, `if passed || state.moved { moves!(); }` **always** calls `doubt!()` (`doubt = true`, `stopped = false`, emits `"-Z"`). Thus:
    - `env -S 'A=1 ${MAKE} -j${J} sudo id'` is **Denied** (`privilege-escalation`, stronger than its current Ask);
    - `env -S 'A=1 ${MAKE} -j${J} env -${X} "rm -rf /"'`, `env -S 'A=1 ${MAKE} -j${J} s${U}do id'`, and `env -S 'A=1 ${JAVA_HOME}/bin/java -Xmx${M} -jar ${D}/x.jar'` still **Ask**;
    - `env -S 'A=1 -j${J} sudo id'` (no `${MAKE}`, so `reads_on == false`) still **Asks**.
- **Smallest fix:** Add one arm to the `opaque |= match (doubt, option)` block at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4534-L4540):
  ```rust
  _ if ended
      && unset
      && reads_on
      && before.starts_with('-')
      && !before.contains('/')
      && !w.contains(VAR_AGAIN) =>
  {
      false
  }
  ```

## Already on dev
- `env --unset sudo id`, `env --unset sudo env -S 'echo hi'`, and `env --C/ rm -rf tmp` (issue 134, by orchestrator decision).
- `bash -c '"c"url …' | sh`, `env -i tar -cf/dev/sda x`, `env A=1 tar -cf/dev/sda x`, `eval 'tar -cf/dev/sda x'`, `env "$(echo -S)" 'sudo id'`, and user Deny rules on nested `env -S` commands.
- **Not findings (D-P003 / D-P019, already allowed on `dev` without `env -S`):** `env -S '${A} make sudo id'`, `env -S '${A} -Smake sudo id'`, `env -S '${A} -u sudo id'`, `env -S '${A} -u -S "sudo id"'`, `env -S '${A} -S "make B=1" sudo id'`, and `env -S '${A} -S "--split-string=make" sudo id'` (all require `A="-u"`).

## Checked and fine
- **Round 9 Finding 2 (assignment-only `${A}/x`):** Closed across all seven review cases and neighbours (`-q=1`, `--q=1`, `-j${J}`, `--q=${J}`, chained options, `--split-string=make`, `-S"make B=1"`, `-S-q=1`); every word between `${A}/x` and an assignment-position option must contain `'='` or `VARS` (`equals == true`), so `reads_on` stays `true`.
- **`reads_on` invariants:** Starting afresh on a second `env` or a wrapper is sound (a second `env` starts with options open; a wrapper does not parse assignments); treating `-u${X}`, `-u ${X}`, and `-C ${D}` as values only is sound (they never end options); `stops` cannot mask `VAR_AGAIN` because every `split!` on a text containing `VARS` already sets `opaque = true`.
- **`equals` before `glued_splits` and `show_vars`:** Sound where read in `split!` — taking `equals` before `show_vars` ensures `-S${B}` behind `${A}/x` still doubts and denies `sudo id`, and taking it before `glued_splits` only preserves `equals = true` when a stripped `--split-string=` prefix itself contained `'='`.
- **Handoff on `env -S '${A} make sudo id'`:** Accurate (`dev` allows `env $A make sudo id`, and `-Smake` behaves the same way under D-P019).
- **No weaker verdicts than `dev`:** Round 9 only touched `read_env_options` (`EnvRead != AsBefore`) and only makes `stopped` false / calls `doubt!()` more often; note that `env -S '${A} --split-string="-S \"sudo\\\\_id\""'` moves from Deny (round 8) to Ask (round 9) because `doubt!()` stops inner `-S` splitting in `Unset`, which is still strictly stronger than `dev`'s `Allow`.
- **Tests, comments, numbers, and owned paths:** Only brief-owned code paths (plus agent docs) are changed; `adversarial_m1_18.rs` only edits `fix3_finding2_unbounded_wrappers_and_interpreters`; `i48_steps_are_noted_only_when_one_is_left_out` and `a_denied_line_stays_denied_when_the_budget_ends` (updated in round 6 to use `\_`) test what they claim; the `--unset` comment at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4576-L4580) is corrected; and the handoff's counts (`30, 51, 41, 41`, `304` + `12` in `an_option_behind_a_possible_assignment_may_be_one_too`, `shell.rs` +13 net / 21 new / 14 comments) all match the branch.
