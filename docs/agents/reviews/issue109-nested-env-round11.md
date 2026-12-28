# issue109-nested-env review, round 11 (Neon)

## Verdict
**request changes** — Round 10's three findings are closed for their listed shapes and nothing is weaker than on `dev`, but auditing the round 10 rework turns up **four findings** (all giving `Allow` under Full Access to blocked commands executed by real `env`, two of them regressions from round 9):
1. `is_an_option_of_env` misses variable options (`-${B}`, `-i${B}`, `--sp${B}`), and Finding 3's new arm then suppresses `opaque` behind a `--` or `B=1` that `${A}` may have taken as `-u`/`-a`/`-P`'s value — flipping `env -S '${A} -- -${B} "rm -rf /"'` from **Ask** (round 9) to **Allow**.
2. `read_env_argv` sets `fixed = Some(out.len())` on a `takes_no_path` wrapper without checking whether the preceding `env` exited with `took == true` (`${A}` may consume `nohup` as `-u`'s value) — flipping `env -S '${A} nohup ${V}/tmp sudo id'` from **Ask** (round 9) to **Allow**.
3. `shifted_value!` checks `!text.chars().all(plain)`, which is vacuously `false` for an empty text `""`, giving **Allow** to `env -S '${A} -u -S "" sudo id'`.
4. `takes_the_next` and `holds_a_text` miss variable-prefixed shifted values (`${B}S"sudo id"`, `${B}="rm -rf /"`, `${B}nset`, `${B}n`, `${B}split-string`), giving **Allow** to blocked commands behind `${A} -u`.

## Findings

### 1. Regression from round 9: `is_an_option_of_env` misses variable options behind `${A} --` / `${A} B=1`, and Finding 3's arm lets them through as `Allow`
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4484-L4493), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4666-L4671), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4776-L4783), and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4862-L4867).
- **Cases (all run the blocked command on real `env`, all got `Ask` in round 9 `21e36ef4`, and all get `Allow` under Full Access now):**
  - `env -S '${A} -- -${B} "rm -rf /"'` (`A="-u"`, `B="S"` → GNU, FreeBSD, macOS `env` unset `"--"` and run `rm -rf /`)
  - `env -S '${A} -- -i${B} "rm -rf /"'` (`A="-u"`, `B="S"` → GNU, FreeBSD, macOS `env` → runs `rm -rf /`)
  - `env -S '${A} -- -${B}"sudo id"'` (`A="-u"`, `B="S"` → GNU, FreeBSD, macOS `env` → runs `sudo id`)
  - `env -S '${A} -- --sp${B} "rm -rf /"'` (`A="-u"`, `B="lit-string"` → GNU `env` → runs `rm -rf /`)
  - `env -S '${A} B=1 -${B} "rm -rf /"'` (`A="-a"` on GNU or `A="-P"` on FreeBSD/macOS, `B="S"` → runs `rm -rf /`)
- **Trace (`env -S '${A} -- -${B} "rm -rf /"'`):**
  1. `EnvRead::Kept` stops at `${A}` → `Allow`.
  2. `EnvRead::Unset`:
     - `${A}` sets `state.moved = true`, `reads_on = true`, `may_take = true`, and continues.
     - `"--"` has `took = true`, and checks `is_an_option_of_env("-\u{FDD0}B\u{FDD2}", m)` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4778). Because `unknown` does not exclude `VARS`, `is_an_option_of_env` returns `false` (and for `--sp${B}`, `env_long` returns `None`). So `"--"` does not call `doubt!()` and sets `ended = true`.
     - `"-${B}"` has `equals = true` (keeping `reads_on = true`), `ended = true`, `w.starts_with('-')`, and `!w.contains('/')`, so it hits Finding 3's new arm at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4669-L4671) and leaves `opaque = false` (whereas in round 9 it hit `_ => unknown_command_asks("-${B}") == true` → `Ask`). It then calls `doubt!()`, empties `-${B}` to `"-"`, and emits `"rm -rf /"` as a single word → **`Allow`**.
- **Fix:** In `is_an_option_of_env` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4484-L4493)), treat `VARS` as possibly completing a known option:
  - for short options: `let unknown = |c| !"SuCPaLU".contains(c) && !VARS.contains(&c);`
  - for long options (`w.starts_with("--") && w != "--"`): when `w.contains(VARS)`, take `before = w.split(VARS).next().unwrap_or("")` and return `true` if `env_long(before, m).is_some()` or any `env` long option starts with `before` (so `--sp${B}`, `--ch${B}`, `--ar${B}`, `--s${B}` match, while `--jobs=${J}` and `-j${J}` stay `false`).

### 2. Regression from round 9: `read_env_argv` sets `fixed` on a safe wrapper even when a preceding `env` ended with `took == true`
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3972-L3988), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4047-L4049), and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4878-L4887).
- **Cases (all run the blocked command on real GNU, FreeBSD, and macOS `env`, all got `Ask` in round 9 `21e36ef4`, and all get `Allow` under Full Access now):**
  - `env -S '${A} nohup ${V}/tmp sudo id'` (`A="-u"`, `V="X="` or `V="-u"` or `V="-C"` → `env -u nohup X=/tmp sudo id` → runs `sudo id`)
  - `env -S '${A} nohup ${V}/tmp s${U}do id'` (`A="-u"`, `V="X="`, `U="u"` → runs `sudo id`)
  - `env -S '${A} nohup ${V}/tmp env -${X} "rm -rf /"'` (`A="-u"`, `V="X="`, `X="S"` → runs `rm -rf /`)
  - `env -S '${A} -u -u nohup ${V}/tmp sudo id'` (`A="-u"`, `V="X="` → `(-u -u) (-u nohup) X=/tmp sudo id` → runs `sudo id`)
  - Same with `nice`, `setsid`, `command`, `command -v`, `builtin`, `arch`, `ionice`, `unbuffer`, `busybox`, or `toybox` in place of `nohup` (e.g., `env -S '${A} command -v ${V}/tmp sudo id'` with `A="-u"`, `V="X="` → `env -u command -v X=/tmp sudo id` → runs `sudo id`).
- **Trace (`env -S '${A} nohup ${V}/tmp sudo id'`):**
  1. `EnvRead::Kept`: `read_env_options` stops at `${A}`; in `read_env_argv`, `nohup` sets `wrapped = Some(3)` (`from = 3`), while `unwrap_checked_at(&words)` stops at `${A}` (`command = 1`), so `own_words = 3..2` is empty → `Allow`.
  2. `EnvRead::Unset`:
     - `read_env_options` skips `${A}` (`may_take = true`), sees `"nohup"` with `took = true`, pushes `"nohup"` back onto `todo`, and returns `opaque = false` — discarding `took`.
     - `read_env_argv` unwraps `"nohup"` (`safe = takes_no_path("nohup") = true`), leaves `unsure = false`, and sets `fixed = Some(2)` pointing at `${V}/tmp`.
     - Line 4048 filters `k = 2` out of `movable` (`k == command && fixed == Some(k)`), and `empty_vars` preserves `${V}/tmp` → **`Allow`** (in round 9 without `fixed`, `k = 2` stayed in `movable` → **`Ask`**).
- **Fix:** Carry `took` out of `read_env_options` (e.g., record it on `EnvState` or return `(opaque, took)` when stopping at the command word at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4886)), and set `unsure |= took;` in `read_env_argv` right after `read_env_options` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3975)). Ordinary lines (`nohup ${JAVA_HOME}/bin/java -jar x.jar`, `nohup env ${JAVA_HOME}/bin/java -jar x.jar`, `A=1 nohup ${JAVA_HOME}/bin/java -jar x.jar`) have `took == false` and stay `Allow`.

### 3. `shifted_value!` treats an empty `-S` text (`""`) as plain, giving `Allow` to `env -S '${A} -u -S "" sudo id'`
- **Where:** `shifted_value!` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4580-L4589).
- **Cases (all run the blocked command on real `env` and get `Allow` under Full Access):**
  - `env -S '${A} -u -S "" sudo id'` (`A="-u"` → `(-u -u) (-S "") sudo id` → runs `sudo id` on GNU, FreeBSD, macOS)
  - `env -S '${A} -u -S "" rm -rf /'` (`A="-u"` → runs `rm -rf /` on GNU, FreeBSD, macOS)
  - `env -S '${A} -u -S "" -u -q env -${X} "rm -rf /"'` (`A="-u"`, `X="S"` → runs `rm -rf /` on GNU, FreeBSD, macOS)
  - `env -S '${A} -u --split-string "" sudo id'` (`A="-u"` → runs `sudo id` on GNU)
  - `env -S '${A} -u ${B} "" sudo id'` (`A="-u"`, `B="-S"` → runs `sudo id` on GNU, FreeBSD, macOS)
  - `env -S '${A} -u -S' "" sudo id` (`A="-u"` → runs `sudo id` on GNU, FreeBSD, macOS)
- **Trace (`env -S '${A} -u -S "" sudo id'`):**
  - In `EnvRead::Unset`, `${A}` sets `may_take = true`; `"-u"` calls `shifted_value!()` with `v = "-S"` and `text = ""`. `text.starts_with('-')` is `false` and `"".chars().all(plain)` is vacuously `true`, so `splits = false` and `value!()` consumes `"-S"`. Then `""` is read as the command word, leaving `sudo id` as its arguments → **`Allow`**.
- **Fix:** Check `text.is_empty()` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4585):
  ```rust
  (v.ends_with(['S', VAR_END]) || v.starts_with("--s"))
      && (text.is_empty() || text.starts_with('-') || !text.chars().all(plain))
  ```

### 4. `takes_the_next` and `holds_a_text` miss variable-prefixed shifted values (`${B}S"sudo id"`, `${B}="rm -rf /"`, `${B}nset`)
- **Where:** `takes_the_next` and `holds_a_text` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4449-L4481), and `shifted_value!` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4584).
- **Cases (all run the blocked command on real `env` and get `Allow` under Full Access):**
  - `env -S '${A} -u ${B}S"sudo id"'` (`A="-u"`, `B="-"` → `(-u -u) -S"sudo id"` → runs `sudo id` on GNU, FreeBSD, macOS)
  - `env -S '${A} -u ${B}Ssudo\\_id'` (`A="-u"`, `B="-"` → `(-u -u) -S"sudo\_id"` → runs `sudo id` on GNU, FreeBSD, macOS)
  - `env -S '${A} -u ${B}="rm -rf /"'` (`A="-u"`, `B="--split-string"` → `(-u -u) --split-string="rm -rf /"` → runs `rm -rf /` on GNU)
  - `env -S '${A} -u ${B}nset -q env -${X} "rm -rf /"'` (`A="-u"`, `B="--u"`, `X="S"` → `(-u -u) (--unset -q) env -S "rm -rf /"` → runs `rm -rf /` on GNU)
  - `env -S '${A} -u ${B}n -q env -${X} "rm -rf /"'` (`A="-u"`, `B="--u"`, `X="S"` → `(-u -u) (--un -q) env -S "rm -rf /"` → runs `rm -rf /` on GNU)
  - `env -S '${A} -u ${B}split-string "rm -rf /"'` (`A="-u"`, `B="--"` → `(-u -u) --split-string "rm -rf /"` → runs `rm -rf /` on GNU)
- **Trace (`env -S '${A} -u ${B}S"sudo id"'`):**
  - In `EnvRead::Unset`, `v = "\u{FDD0}B\u{FDD2}Ssudo id"` has `before = ""` and `last = "Ssudo id"`. `takes_the_next` returns `false` (`last` is neither empty nor a single value letter) and `holds_a_text` returns `false` (requires `before.starts_with('-')`). `value!()` pops `v` and emits `"-u"`, `"Ssudo id"` → **`Allow`**.
  - On `${A} -u ${B}nset -q env -${X} "rm -rf /"`, `takes_the_next` and `holds_a_text` both return `false`, so `may_take` drops to `false`, `"-q"` sets `stopped = true`, and `-${X}` is ignored → **`Allow`**.
- **Fix:**
  - In `takes_the_next` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4462-L4467)): when `before.is_empty() && !w.contains('=') && !w.contains('/')`, also return `true` if `LONG.iter().any(|name| name[2..].contains(last))` (catching `${B}nset`, `${B}n`, `${B}hdir`, `${B}rgv0`, `${B}split-string`, while keeping `${D}/x.py` and `${FILE}.py` `false`).
  - In `holds_a_text` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4473-L4480)): when `before.is_empty()` and the substring after the first `VAR_END` does not start with `'/'`, also return `true` if `w.contains('=')` or the tail after `rsplit_once(VAR_END)` has `tail.trim_start_matches(FLAGS).starts_with('S')` (catching `${B}S"sudo id"`, `${B}S"rm -rf /"`, `${B}iS"rm -rf /"`, `${B}Ssudo\_id`, `${B}="rm -rf /"`, `${B}split-string="rm -rf /"`, while keeping `${D}/x.py`, `${D}/x${N}`, and `${FILE}.py` `false`).
  - In `shifted_value!` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4584)): also treat `v.rsplit_once(VAR_END).is_some_and(|(_, tail)| !tail.is_empty() && "split-string".contains(tail))` as possibly splitting `text` (catching `${B}split-string "rm -rf /"`).

## Already on dev
- `env --unset sudo id`, `env --unset sudo env -S 'echo hi'`, and `env --C/ rm -rf tmp` (issue 134).
- `bash -c '"c"url …' | sh`.
- **Not a finding (D-P003 / D-P019, already allowed on `dev` without `env -S`):** `env -S '${A} -u s${U}do id'` and `env -S '${A} -u ${D}/s${U}do id'` (`A="-u"`), the same class as `env -S '${A} -u sudo id'` and `env -S '${PYTHON} -u ${D}/x${N} -q ${D}/y'`.

## Checked and fine
- **`takes_no_path` list ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4135-L4154)):** Checked all 14 entries against GNU coreutils, util-linux, BusyBox, Toybox, Expect, and macOS/FreeBSD:
  - `nohup`, `builtin`, `command`, `busybox`, `toybox`, `setsid`, `unbuffer`, `arch` (macOS uses `strcmp`, no attached values): none accepts `-x/path` or `--long=y/path` and runs the next word.
  - `nice` and `ionice`: all numeric/class parsers (`xstrtol`, `strtol` with `*ep != '\0'`, `strtos32_or_err`, BusyBox `xatoi`, Toybox `atolx`) reject `/`, and `ionice -p/-P/-u` does not exec a command.
  - `timeout`, `chroot`, `chrt`, `taskset`: all use `+`/`^` or BSD `getopt` and stop option parsing at their operand. When `${V}/x` stands before or in place of the operand (`timeout ${V}/x 5 sudo id`, `chroot ${V}/x / sudo id`, `chrt ${V}/x 1 sudo id`, `taskset ${V}/x 1 sudo id`), `k < command`, so `fixed` does not exempt it (it asks; `taskset -c ${V}/x sudo id` puts `sudo` at `command` and denies).
- **`a_path_from_a_variable` in `stops_without_its_number` and `pass_wrapper`'s `nice` exception ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4170-L4183), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4270-L4273)):** Sound — no `timeout` duration/signal or `nice` adjustment accepts `/`, and real `env` rejects `/` inside `${...}` variable names.
- **Finding 3's arm behind true `A=1` / `--` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4669-L4671)):** Sound whenever `ended` was not preceded by `took` (Finding 1): `!w.contains('/')` blocks `-j${J}/s${U}do`, `w.contains(VAR_AGAIN)` catches nested `-S` splits, and `moves!()` puts every word behind `-j${J}` into `doubt` (`stopped = false`).
- **Handoff table "Why (a) holds, value by value" ([issue109-nested-env.md](../../../docs/agents/handoffs/issue109-nested-env.md#L48-L59)):** No value reaches a blocked command (beyond `-Ssudo`, already noted under D-P019). Two minor wording notes to clean up when updating the handoff:
  - Row 4 (`-i`, `-`, `-v`): behind a lone `-`, GNU `env` ends option parsing like `-i --`, so `-std=c11` and `-Dx=1` are assignments there (running `-o`/`-jar`, which still don't exist), not program names.
  - Row 7 (`Any of these before /bin/java`): `JAVA_HOME="-S-u #"` / `"-S-a #"` / `"-S-- #"` comments out `/bin/java` and acts like `-u`/`-a`/`--` (still stops at `-jar` in Example 4, or reaches `${D}/x.js` in single-option lines, same D-P019 rule as Row 2).
  - Also update the "Every kind that went from Ask to Allow between round 9 and round 10" counts after fixing Findings 1 and 2.
- **No weaker verdicts than `dev`, owned paths, and test counts:** `check_as_before` is unchanged; all modified code files are within the brief's owned paths; the test counts (`33`, `51`, `41`) and `shell.rs` delta (`+161 / -16 = +145`) match the branch.
