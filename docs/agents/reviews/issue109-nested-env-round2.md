# issue109-nested-env review, round 2 (Neon)

## Verdict
**request changes** — five concrete ways an always-blocked command run by GNU, FreeBSD, or Apple `env` still gets **Allow under Full Access** (four introduced in the round-1 rework, one remaining in `known_folders`), plus one budget regression where a near-limit line without `env` can newly ask.

**On `UNKNOWN_COMMAND_ASKS` (open choice for Pedro, not counted as a finding):**
- With `UNKNOWN_COMMAND_ASKS = true`: once Findings 1–5 are fixed, no always-blocked command behind a leading `${X}` gets an Allow that `dev` doesn't already give for the shell's `$X` (in the current code, `env -S '-u ${NOPE} make ${X}'` with `X="-Srm -rf /"` and `env -S 'xargs -I ${NOPE} R ${CMD} id'` still slip through via Findings 1 and 3).
- With `UNKNOWN_COMMAND_ASKS = false`: **yes**, an always-blocked command gets an Allow under Full Access that `dev` does **not** give for the shell's `$X`. With `X="-Srm -rf / #"`, `env -S '${X}'`, `env -S '${X}/bin/foo'`, and `HOME='-Srm -rf / #' env -S '${HOME}/x'` re-parse the expanded word as **`env`'s `-S` option**, splitting `"rm -rf / #..."` and running **`rm -rf /`**. In the shell, `$X` / `"$X/bin/foo"` only attempts to exec a program literally named `-Srm` (or `-Srm -rf / #/bin/foo`) and cannot inject an option-splitting pass.

## Findings

### 1. `read_env_options` skips `unknown_command_asks` behind `by_moves` (`Kept`) and in `Unset`, allowing blocked commands with embedded variables (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4343-L4367) (`read_env_options`)
- **Cases (all run the blocked command on GNU, FreeBSD, and Apple `env`):**
  1. **Default environment (`PATH` set, `NOPE` unset — no custom variables):**
     - `env -S '-u${PATH} -u FOO -u${NOPE} X r${NOPE}m -rf /'`
     - `env -S '-u${PATH} -u FOO -u${NOPE} X s${NOPE}udo id'`
     - `env -S '-u${PATH} -u FOO -u${NOPE} X ${CMD} id'` (even with `UNKNOWN_COMMAND_ASKS = true`)
     - **Real `env`:** outer `-S` splits to `["-u<PATH>", "-u", "FOO", "-u", "X", "rm", "-rf", "/"]` -> unsets `<PATH>`, `FOO`, `X` and runs **`rm -rf /`** (or **`sudo id`**).
     - **Atrium:** `AsBefore` sees command `X`. In `Kept`, `-u${PATH}` sets `moved = true` (`opaque = false`) and `-u${NOPE}` triggers `moves!()`, setting `by_moves = true` and `doubt = true` (still `opaque = false`). Then `r${NOPE}m` enters `if doubt { opaque |= !by_moves && ... }` — because `by_moves` is `true`, `opaque` stays `false`, and `Kept` emits literal `"r${NOPE}m"` (`expand_unknown_env_cmd` does not recognize `"r${NOPE}m"`). In `Unset`, `-u${PATH}` strips to `"-u"` and consumes the second `"-u"`, so `read_env_options` returns at `"FOO"` (`opaque = false`) -> **Allow under Full Access**.
  2. **One moving word + embedded variable in command name (`NOPE` unset, `M=m` / `U=u`; or `V="="`, `M=m`):**
     - `env -S '-u ${NOPE} make r${M} -rf /'`
     - `env -S '-u ${NOPE} make s${U}do id'`
     - `env -S '/opt/${V}/bin/node r${M} -rf /'`
     - **Real `env`:** `-u` consumes `make` (or `/opt/=/bin/node` is an assignment) and `env` runs **`rm -rf /`** / **`sudo id`**.
     - **Atrium:** `AsBefore` and `Kept` stop at `make` / `/opt/${V}/bin/node` (`opaque = false`). In `Unset`, `read_env_options` reaches `r${M}` / `s${U}do`, but line 4353 checks `opaque |= !unset && unknown_command_asks(&w)`, leaving `opaque = false`, and line 4369 strips `${M}`/`${U}` to `"r"` / `"sdo"` -> **Allow under Full Access**. (Similarly, with `UNKNOWN_COMMAND_ASKS = true`, `env -S '-u ${NOPE} make ${X}'` with `X="-Srm -rf /"` gets Allow despite `-S` injection.)
- **Fix:**
  - In `if doubt` (line 4345): only suppress `unknown_command_asks(&w)` via `by_moves` when `unset && vanishes(&w)`. In `Kept` (`!unset`), `unknown_command_asks(&w)` must still set `opaque = true` even when `by_moves` is true (ordinary lines like `env -S '-u ${NAME} make ${X} install ${Y}'` stop at `make` in `Kept` with `doubt == false`), and in `Unset`, any non-vanishing embedded variable (`!w.starts_with(VAR) && var_names_any(&w)`) must still set `opaque = true`.
  - In `else if !assigns` (line 4353): set `opaque |= unknown_command_asks(&w)` unconditionally whenever `!w.starts_with(VAR)` (embedded variables like `r${M}` / `s${U}do` must ask in `Unset` too); if `UNKNOWN_COMMAND_ASKS = true` is kept for `-S` safety, note that skipping `vanishes(&w)` in `Unset` still allows `env -S '-u ${NOPE} make ${X}'` with `X="-Srm -rf /"`.

### 2. `read_env_options` still consumes the next word on `--unset`/`--chdir`/`--argv0` while in `doubt`, swallowing `-S` without `env`-splitting it (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4394-L4415) (`read_env_options`)
- **Cases (GNU, FreeBSD, and Apple `env`, in a default environment: `PATH` set, `NOPE` unset):**
  - `env -S '-u${PATH} -u FOO -u${NOPE} --unset -S "rm\\_-rf\\_/"'`
  - `env -S '-u${PATH} -u FOO -u${NOPE} --unset -S "\\_sudo id"'`
  - `env -S '-u${PATH} -u FOO -u${NOPE} --argv0 -S "rm\\_-rf\\_/"'`
- **Trace (`env -S '-u${PATH} -u FOO -u${NOPE} --unset -S "rm\\_-rf\\_/"'`):**
  - **Real `env`:** outer `-S` splits to `["-u<PATH>", "-u", "FOO", "-u", "--unset", "-S", "rm\\_-rf\\_/"]`. `-u` takes `"--unset"` as its optarg (valid on GNU, FreeBSD, and macOS), then `-S` splits `rm\_-rf\_/` on `\_` and runs **`rm -rf /`** (or **`sudo id`**).
  - **Atrium:** `AsBefore` consumes `"-S"` under `"--unset"`, leaving one word `"rm\\_-rf\\_/"`. `Unset` stops at `"FOO"` (as in Finding 1). In `Kept`, `-u${NOPE}` enters `doubt = true`, emitting `"-Z"`, then `"--unset"` hits `if !ended && w.starts_with("--")` (which does not check `doubt`), calls `value!()`, and emits `"-S"` unsplit into `out`. `expand_unknown_env_cmd` later finds `"-S"` and runs shell `split_words("rm\\_-rf\\_/")`, producing one word `["rm_-rf_/"]` instead of `["rm", "-rf", "/"]` -> **Allow under Full Access**.
- **Fix:** Inside `if !ended && w.starts_with("--")`, when `doubt` is `true`, emit `w` without calling `value!()` for `("--unset" | "--chdir" | "--argv0", None)`, matching how `if doubt && is_option(&w)` already handles `-u`/`-C`/`-a`.

### 3. `read_env_argv` strips embedded variables (`s${U}do`, `g${I}t`) when building `entry` behind wrappers (`xargs -I`) (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3943-L3962) (`read_env_argv`)
- **Cases (GNU, FreeBSD, and Apple `env` + `xargs`):**
  - `env -S 'xargs -I ${NOPE} R s${U}do id'` (`NOPE` unset, `U=u`)
  - `env -S 'xargs -I ${NOPE} R g${I}t push -f'` (`NOPE` unset, `I=i`)
  - `env -S 'xargs -I ${NOPE} R ${CMD} id'` (`NOPE` unset; bypasses even with `UNKNOWN_COMMAND_ASKS = true`)
- **Trace (`env -S 'xargs -I ${NOPE} R s${U}do id'`):**
  - **Real `env` + `xargs`:** splits to `["xargs", "-I", "R", "sudo", "id"]` -> runs **`sudo id`** (or **`git push -f`**).
  - **Atrium:** `AsBefore` sees command `R s${U}do id`. In `Kept`, `command = 4` (`"R"`), `may_be_number("R")` is `false` (so `opaque` stays `false`), and line 3956 checks `out[k].contains(VARS)` instead of `vanishes(&out[k])`, calling `show_vars(..., true)` and turning `"s${U}do"` into `"sdo"` (removing `$` and `{`). `entry` is `["env", "-I", "R", "sdo", "id"]`, which `unknown_words_could_be_dangerous` passes as harmless. In `Unset`, `s${U}do` is also stripped to `"sdo"` -> **Allow under Full Access**.
- **Fix:** At line 3956, only strip/drop `out[k]` when `vanishes(&out[k])` (so `"s${U}do"` / `"g${I}t"` stays `"s${U}do"` in `entry` and triggers `could_hide_a_command`); and at line 3944, check `unknown_command_asks` on `out.get(command + 1)` whenever the shifted word at `command` may be absorbed by the wrapper (not only when `number(command)` is true).

### 4. `may_be_number` misses `\n`, `\r`, `\v`, `\f` leading whitespace skipped by `timeout`'s `strtod` (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3972-L3978) (`may_be_number`)
- **Cases (GNU, FreeBSD, and Apple `env` + `timeout`, with `T=-s`):**
  - `env -S 'timeout ${T} KILL \n5 sudo id'`
  - `env -S 'timeout ${T} KILL \v5 rm -rf /'` (likewise `\r5`, `\f5`)
- **Trace:**
  - **Real `env` + `timeout`:** `env -S` turns `\n5` into `"\n5"`, running `timeout -s KILL $'\n5' sudo id`. `timeout` parses the duration with `strtod`, which skips all C `isspace()` characters (`' '`, `'\t'`, `'\n'`, `'\v'`, `'\f'`, `'\r'`), running **`sudo id`** / **`rm -rf /`**.
  - **Atrium:** `AsBefore` takes `${T}` as duration and sees command `KILL`. `Kept` checks `may_be_number("\n5")`, which only trims `[' ', '\t', '+']` and returns `false`, so `fixed = true` skips `note_left_out`. `Unset` drops `${T}`, takes `"KILL"` as duration, and sees command `"\n5"` -> **Allow under Full Access**.
- **Fix:** In `may_be_number`, trim all ASCII whitespace before `+` (`trim_start_matches(|c: char| matches!(c, ' ' | '\t'..='\r' | '+'))`).

### 5. `known_folders` misses indirect mutations of `HOME`/`PWD` (`eval`, `source`/`.`, attached `printf -v`, `declare -n`) (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3533-L3570) (`known_folders`)
- **Cases (all run **`sudo id`** on GNU, FreeBSD, and Apple `env`, and get **Allow under Full Access**):**
  - `X=HO; Y="ME='-Ssudo id #'"; eval "$X$Y"; env -S '${HOME}/x'` (`eval` is not in `names`, and `"$X$Y"` has no `=`).
  - `X=HO; printf -v${X}ME '%s' '-Ssudo id #'; env -S '${HOME}/x'` (`last == "-v"` misses attached `-v${X}ME`, which bash accepts).
  - `X=HO; declare -n r=${X}ME; r='-Ssudo id #'; env -S '${HOME}/x'` (on `r=${X}ME`, `w.split_once('=')` takes `Some(("r", _))` and skips `names` / RHS).
  - `source /tmp/s; env -S '${HOME}/x'` (and `. /tmp/s; env -S '${HOME}/x'`).
- **Why this is worse than D-P003's `$HOME`:** in the shell, `HOME='-Ssudo id #'; "$HOME/x"` fails to exec `-Ssudo id #/x`, whereas `env -S '${HOME}/x'` parses the expanded word as `-S` with value `"sudo id #/x"` and executes **`sudo id`**.
- **Fix:** In `known_folders`, return `NONE` when a command word is `eval`, `source`, or `.`, when `w` is an attached `-v...` whose tail satisfies `built`, or when `names` is true and `built(w)` is true regardless of whether `w` contains `=`.

### 6. `budget_beside_the_rules` charges `second` unconditionally before checking whether any unit uses `env`
- **Where:** [mod.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L384-L398) (`check_command_noting_cd`)
- **Case:** Any line with **no `env`** whose `check_as_before` finishes with `0 < m.remaining_units() < 2 * bytes` (or runs out in `env_reads_more` on `second`): `budget_beside_the_rules` returns `ComputeBudget::new(0, 0)`, `second.charge(bytes as u64)` returns `Err(Exhausted)` before `env_reads_more` even runs, `check_command_noting_cd` takes `hard_deny_reserve`, and a non-`env` line that succeeded on `dev` newly becomes `Ask:Exhausted` (unmentioned in the handoff's row 9, which only describes lines with `env -S`).
- **Fix:** Check `shell::env_reads_more(&a.units, m)` first and only build/charge `second` for lines where `env_reads_more` returns `true`.

## Already on dev
- `env -i tar -cf/dev/sda x`, `env A=1 tar -cf/dev/sda x`, `eval 'tar -cf/dev/sda x'`, substituted options (`env "$(echo -S)" 'sudo id'`), and user Deny rules on commands nested inside `env -S`: unchanged from `dev` and noted in the handoff.

## Checked and fine
- **Round 1 findings fixed/rightly rejected:**
  - **Row of 13+ plain wrappers:** Fixed cleanly via the `at` cursor and only decrementing `left` on branching/mutating wrappers (`copied` bounds `orig_a` to prevent quadratic copying); linear cost tested at 400/800 and gate verdicts tested up to 300.
  - **Finding 1 (backslash before `${X}` / `${${X}}`):** Fixed in `split_env_text` (`if VARS.contains(&e)` and `name.contains(VARS)`).
  - **Finding 2 (reading past non-wrapper commands / `find -exec`):** Fixed via `pass_wrapper` and stopping on `find`.
  - **Finding 3 (options after assignments and `-`):** Assignments now set `ended = true` and `assigned = true`; rejecting `ended = true` on a lone `-` for macOS is verified and the hybrid `dashed` rule covers both GNU (`--x=y` ends options, `-x=y` enters `doubt`) and macOS (short options still read behind `-`), denying all 7 round-1 cases.
  - **Finding 7 (user Deny rule lost):** `budget_beside_the_rules` keeps at least half of `m` and `words * 2` target capacity for `targets.append` and P3, and runs `check_on_reserve` when `second` exhausts while `m` stays non-exhausted.
  - **Finding 8 (two test gaps):** Both fixed — [dev/tests.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/tests.rs#L1831-L1867) (`i48_steps_are_noted_only_when_one_is_left_out`) now checks the gate-level 64-vs-65 `env` Allow-to-Ask transition alongside the lexer assertion, and [issue109_nested_env.rs](../../../crates/atrium-core/tests/issue109_nested_env.rs#L614-L637) (`a_denied_line_stays_denied_when_the_budget_ends`) now exhausts the budget on `env -S '-S "rm -rf ..."'` (proving `ASK` without `/` and `RM` with `/` via Step 7 of `check_in_steps`).
  - **Finding 9 (handoff table & `parse_split_string` typo):** Fixed.
- **First reading, `env_reads_more`, cost, owned paths, test hygiene:** `check_as_before` matches `origin/dev`'s `check_command_noting_cd` line by line; `env_reads_more` covers `env` and command-substitution heads across all units; `glued_splits` and `split_env_text` stay linear and charge before work/allocation; only owned paths (plus brief/round-1 review) changed, with `adversarial_m1_18.rs` touching only the two allowed rows of `fix3_finding2_unbounded_wrappers_and_interpreters` and `deny.rs` leaving `grep` untouched; tests are deterministic with no wall-clock checks or leaked processes/files.
