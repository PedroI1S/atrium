# issue109-nested-env review, round 1 (Neon)

## Verdict
**request changes** — six concrete ways an always-blocked command run by GNU, FreeBSD, or Apple `env` still gets **Allow under Full Access**, one case where a user Deny rule weakens from Deny to Ask, and two test/handoff issues.

## Findings

### 1. Backslash before `${X}` in a nested `-S` skips the `VAR -> VAR_AGAIN` upgrade (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3557-L3584) (`split_env_text`, `'\\'` arm)
- **Case:** `env -S '-S "A=\\${X} make"'` (with `X='_rm -rf / #'`).
  - **Real `env` (GNU, FreeBSD, Apple):** outer `-S` turns `\\${X}` into `\_rm -rf / #`, yielding `["-S", "A=\\_rm -rf / # make"]`; inner `-S` splits on `\_` and stops at `#`, setting `A=""` and running **`rm -rf /`**.
  - **Atrium:** outer `split_env_text` produces `"A=\\\u{FDD0}X\u{FDD2} make"`. In the inner `split_env_text`, the `'\\'` arm reads `e = '\u{FDD0}'` (`VAR`) and falls into `_ => e` (and similarly `(Some('\''), _)` inside single quotes), emitting `VAR` instead of `VAR_AGAIN`. In `read_env_options`, `before = "A="` contains `=` so `plain = true` and `w.contains(VAR_AGAIN)` is `false`, leaving `opaque = false` and command `make` -> **Allow under Full Access** (whereas `env -S '-S "A=${X} make"'` asks).
- **Fix:** In the `'\\'` arm of `split_env_text`, when `matches!(e, VAR | VAR_AGAIN)`, push `'\\'` if `quote == Some('\'')`, emit `VAR_AGAIN`, copy through `VAR_END`, and advance `rest` past `VAR_END`.

### 2. `read_env_argv` keeps scanning past non-wrapper commands after any wrapper, breaking `find -exec` (Allow under Full Access) and causing false Asks
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3726-L3747) (`read_env_argv`, `behind_wrapper`), interacting with [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L5972-L5981) (`find_exec_units`)
- **Cases:**
  1. **Bypass (Allow under Full Access):** `nohup find . -exec env -S '-u + -S "rm -rf /"' \;` (or `\;` instead of `+`).
     - **Real `nohup` + `find` + `env` (GNU, FreeBSD, Apple):** `find` invokes `env -S '-u + -S "rm -rf /"'`; `unsetenv("+")` succeeds on POSIX, then `-S "rm -rf /"` runs **`rm -rf /`**.
     - **Atrium:** `AsBefore` splits `-S "rm -rf /"` on whitespace (`"rm` is not `rm`). In `Kept`/`Unset`, `read_env_argv` runs on the outer `nohup find ...` unit before `find_exec_units`. Because `nohup` sets `behind_wrapper = true` and `find` never clears it, `read_env_argv` scans past `find . -exec` and splices `env -u + rm -rf /` directly into `find`'s argv (breaking the invariant noted at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L5979)). `find_exec_units` then stops collecting `-exec` at the spliced `"+"`, dropping `rm -rf /` -> **Allow under Full Access**.
  2. **Unnecessary Ask on ordinary lines:** `time echo env -S '${EDITOR} x.txt'` and `nohup echo env -S '-C / foo'` scan into `echo`'s literal arguments and set `opaque = true` or `changes_dir = true` -> newly **Ask** under Full Access.
- **Fix:** Stop advancing `read_env_argv` once a wrapper's own options/operands finish at a non-wrapper command (only continue past wrapper options/operands, never into arbitrary arguments of `find`, `echo`, etc.). `find_exec_units` already calls `read_env_argv` on each `-exec` command after splitting on `;`/`+`.

### 3. `read_env_options` keeps parsing `-S`/`--split-string` after `-` and assignments (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3901-L3905), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3997-L4010) (`read_env_options`)
- **Cases:**
  - `env a.b=1 --split-string=echo rm -rf /`
  - `env -S 'a.b=1 --split-string=echo rm -rf /'`
  - `env -S 'A=1 -S"echo x=1" rm -rf /'`
  - `env - --split-string=echo rm -rf /`
  - `env A=1 --split-string=echo rm -rf /`
  - **Real `env` (GNU `+...` shortopts, FreeBSD, Apple):** option parsing stops at the first non-option (`-`, `A=1`, or `a.b=1`). After an optional lone `-`, every word containing `=` (`--split-string=echo`, `-Secho x=1`) is passed to `putenv`/`setenv` (valid for any non-empty name without `=`), and `env` runs **`rm -rf /`**.
  - **Atrium:** `read_env_options` leaves `ended = false` after `-` and assignments (`A=1`, `a.b=1`), so `--split-string=echo` / `-Secho x=1` is split as `-S`, placing `echo` in front of `rm -rf /` -> **Allow under Full Access**.
- **Fix:** In `read_env_options` (when `!doubt`), set `ended = true` when consuming a lone `-` (and only consume `-` before assignments, not after) and when consuming any `=` assignment. Since `AsBefore` runs unchanged first, this weakens no verdict on `dev`. Update the comment at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3685-L3686) and the test cases in [dev/tests.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/tests.rs#L2376) and [issue109_nested_env.rs](../../../crates/atrium-core/tests/issue109_nested_env.rs#L192-L193) that assumed `-S` is parsed after `-`/`A=1` or `-` after assignments.

### 4. `${HOME}`, `${PWD}`, and `${SHELL}` exemption is bypassed by `env -i` (FreeBSD/macOS) and by indirect unset/set (all builds) (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3501-L3512) (`sets_known_names`) and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3594-L3599) (`split_env_text`)
- **Cases:**
  1. `env -i -S 'r${HOME}m -rf /'` and `env -iS 's${HOME}udo id'` (also with `${PWD}` or `${SHELL}`).
     - **Real FreeBSD and Apple (macOS) `env`:** `-i` clears `environ` immediately inside the `getopt` loop before `-S` runs `split_spaces`/`getenv`, so `${HOME}` expands to `""`, running **`rm -rf /`** or **`sudo id`**.
     - **Atrium:** `sets_known_names` returns `false` (the only `HOME` is after `${`), `split_env_text` leaves `${HOME}` unmarked, `cache.env_vars` and `opaque` stay `false`, and `r${HOME}m` gets **Allow under Full Access**.
  2. `A=HO; unset ${A}ME; env -S 's${HOME}udo id'` and `export $'H\x4fME'=sudo; env -S '${HOME} id'` (GNU, FreeBSD, and Apple), as well as `env -S 'r${SHELL}m -rf /'` when `SHELL`/`PWD` is unset in a minimal environment: `sets_known_names` only checks literal substrings after stripping `'`, `"`, `\`, returning `false` -> **Allow under Full Access**.
  3. **False Ask side-effect:** `sets_known_names` uses substring matching with one boolean for all three names, so `env -S '${HOME}/bin/tool ${OLDPWD}'` or `env -S '${HOME}/bin/tool README_HOME.md'` sets `names_set = true` and newly **Asks** under Full Access.
- **Fix:**
  - Never treat `${HOME}`, `${PWD}`, or `${SHELL}` as known after `-i` / `--ignore-environment`, or when they appear anywhere other than a leading directory prefix (`${HOME}/...`, `${PWD}/...`) — in particular, never when spliced inside a command name like `r${HOME}m`.
  - Treat any dynamic variable mutation in the line (`unset`, `export`, `declare`, `env -u`, `$'...'`, etc., or multiple commands) as setting `names_set = true`, and match variable names on identifier boundaries (per variable) rather than matching `OLDPWD` against `PWD`.

### 5. `read_env_argv` drops unknown-variable words *after* `command` from `entry` (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3775-L3782) (`read_env_argv`)
- **Cases:**
  - `env -S 'timeout ${NOPE} 5 s${NOPE}udo id'`
  - `env -S 'timeout ${NOPE} 5 g${NOPE}it push -f'`
  - `env -S 'timeout ${T} 5 ${CMD}'`
  - **Real `env` + `timeout` (GNU, FreeBSD, Apple):** when `NOPE` is unset, `env -S` splits into `["timeout", "5", "sudo", "id"]` (or `git push -f`), running **`sudo id`** / **`git push -f`**.
  - **Atrium:** `vars` records both `k = 2` (`${NOPE}`) and `k = 4` (`s${NOPE}udo`), `command = 3` (`"5"`), `may_hide` is `false` for both (`k != 3`, `again = false`), and the loop at lines 3777–3781 skips **every** `k` in `vars` — dropping `s${NOPE}udo` (`k = 4`) along with `${NOPE}` (`k = 2`). `entry` is `["env", "5", "id"]`, which `unknown_words_could_be_dangerous` deems harmless -> **Allow under Full Access**.
- **Fix:** Only exclude `k < command` when building `entry` (keep all words at `k >= command`, or set `opaque = true` when any `k >= command` is in `vars` while a variable exists at `k < command`).

### 6. Two-pass `Kept`/`Unset` misses mixed variable states in `read_env_options` (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3846-L3866) (`value!()`), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3896-L3905) (`read_env_options`, `if unset`)
- **Cases (both work on GNU, FreeBSD, and Apple `env`):**
  1. **One set and one unset option value:** `env -S '-u ${PATH} -u FOO -u ${NOPE} X sudo id'` (and attached `env -S '-u${PATH} -u FOO -u${NOPE} X sudo id'`).
     - With default env (`PATH` set, `NOPE` unset), `env -S` produces `["-u", "<PATH>", "-u", "FOO", "-u", "X", "sudo", "id"]` -> runs **`sudo id`**.
     - `Kept` sees command `X sudo id` (`opaque = false`); `Unset` drops `${PATH}` so the first `-u` eats the second `-u`, leaving command `FOO ...` (`opaque = false`) -> **Allow under Full Access**.
  2. **Two `/path/${V}/name` words before the command:** `env -S '/opt/${V}/bin/a /usr/${W}/bin/sudo id'`.
     - With `V="="` and `W="."`, `env` treats `/opt/=/bin/a` as an assignment and executes **`/usr/./bin/sudo id`**.
     - `Kept` sees command `/opt/${V}/bin/a` (`opaque = false`); `Unset` hits `if !option && !before.contains('=') && plain { continue; }` for **both** words, leaving command `id` (`opaque = false`) -> **Allow under Full Access**.
- **Fix:** Whenever `read_env_options` sees a word whose presence/role can shift word alignment (a variable in `value!()` or attached to `-u`/`-C`/`-P`/`-a`/`-L`/`-U` that can vanish when unset, or a `plain` `/path/${V}/name` word before the command that can become an assignment), enter `doubt = true` (emit `"-Z"` and keep the remaining words, or do so once a second such word/option appears) so `expand_unknown_env_cmd` checks every subsequent non-option word as a possible command start and asks if `> MAX_UNKNOWN_STARTS`. Single-variable ordinary lines (`env -S '-u ${NAME} node' x.js`, `env -S '/opt/${V}/bin/node x.js'`) stay Allow under Full Access while both bypasses above are denied as `privilege-escalation`.

### 7. Second reading exhausting the main budget drops `value_targets` before P3, weakening a user Deny rule from Deny to Ask
- **Where:** [mod.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L384-L388) (`check_command_noting_cd`), interacting with [evaluate.rs](../../../crates/atrium-core/src/policy/v4/evaluate.rs#L1007-L1025)
- **Case:** A user has a Deny rule for `/proj/secret.txt`, and the command is `grep -f/proj/secret.txt x; env -S 'node --flag' <~750 file names>` (a line that finishes `check_as_before` within the 16.7M budget on `dev`, but exhausts it during `check_env_texts`).
  - On `dev`, `budget` is not exhausted after `dev::check_command_noting_cd`, so `evaluate.rs:1021` appends `value_targets` (`/proj/secret.txt`) to `targets`, and P3 returns **Deny**.
  - On this branch, `check_env_texts` exhausts `budget`, causing `evaluate.rs:1007-1025` to skip `targets.append(&mut value_targets)`. P3 then runs on `deny_reserve` without `/proj/secret.txt` and returns **Ask (Exhausted)** — weaker than on `dev`.
- **Fix:** Either leave a small margin in `m` when running `check_env_texts` in `mod.rs` (only when `m` still has budget after `check_as_before`) so `value_targets.append` does not fail on `check_env_texts`'s exhaustion, or (if Pedro widens owned paths to include `evaluate.rs`) append `value_targets` before `dev::check_command_noting_cd` / charge it on the deny reserve.

### 8. Two test gaps: `i48_steps_are_noted_only_when_one_is_left_out` and `a_denied_line_stays_denied_when_the_budget_ends`
- **Where:**
  - [dev/tests.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/tests.rs#L1831-L1861) (`i48_steps_are_noted_only_when_one_is_left_out`)
  - [issue109_nested_env.rs](../../../crates/atrium-core/tests/issue109_nested_env.rs#L396-L410) (`a_denied_line_stays_denied_when_the_budget_ends`)
- **Details:**
  1. In `i48_steps_are_noted_only_when_one_is_left_out`, moving one `nohup` from `text("env x5")` to `end` keeps the 64/65 step counts right for the `shell::lex` assertion, **but** the `i48_verdicts(&line)` loop now asserts `Ask` for both 64 and 65 steps (because `check_env_texts` splits all five `--split-string` texts behind `-Z`, hitting `MAX_UNKNOWN_STARTS` on both). That gate-level loop no longer tests `steps.left_out` and disagrees with its doc comment ("not when they just fit: with one left out the line asks under Full Access too").
  2. In `a_denied_line_stays_denied_when_the_budget_ends`, as the handoff notes, no code change made it fail (violating the brief's test requirement): `sudo id;` is caught by `check_on_reserve` regardless of pass order, and `env -S '-S "sudo id"' {files}` at `n = 600, 800` does not exhaust before `check_env_texts` finishes, so Step 7 of `check_in_steps` is never exercised.
- **Fix:**
  1. Keep `i48_steps_are_noted_only_when_one_is_left_out` testing the gate-level Allow-vs-Ask transition for 64 vs 65 steps (e.g., drive the readings without `--split-string`, such as 4 two-way options like `xargs -i -i -i -i` feeding `nohup` chains to `env x5`), or add a dedicated gate-level test for `steps.left_out` and update the comment.
  2. In `a_denied_line_stays_denied_when_the_budget_ends`, precede `env -S '-S "sudo id"'` with a prefix that actually exhausts the main 16.7M budget (e.g., enough words or a 4 KB `-e…` word) so removing Step 7 of `check_in_steps` makes the real-gate test fail with `Ask:Exhausted`.

### 9. Handoff "For Pedro" table omits newly-asking ordinary forms (and a minor source-name typo)
- **Where:** [issue109-nested-env.md](../../../docs/agents/handoffs/issue109-nested-env.md#L8-L17) and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3521)
- **Details:** Beyond the unintended asks in Findings 2 and 4, the "For Pedro" table omits two newly-asking forms under Full Access:
  - A **single** `-S` with a wrapper variable before a command that `unknown_words_could_be_dangerous` flags — e.g., `env -S 'timeout ${T} git status'` or `env -S 'timeout ${T} ./run.sh'` (the table only mentions a *second* `-S` and lists `env -S 'timeout ${T} make'` as staying Allow).
  - Lines with more than 4 two-way wrapper options (`MAX_CHOICES = 4`) before a dangerous-looking word (e.g., `xargs -i -i -i -i -i git status`, `curl x | xargs -i -i -i -i -i make`).
  - Minor: [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3521) names GNU `env.c`'s function `split_string` instead of `parse_split_string` (handoff line 67 has the right name).
- **Fix:** Update the "For Pedro" table in the handoff once Findings 2 and 4 are fixed, and fix the function name in `shell.rs:3521`.

## Already on dev
- **`env -i tar -cf/dev/sda x` and `env A=1 tar -cf/dev/sda x` (Allow under Full Access):** P1's `WrapperKind::Env` ([units.rs](../../../crates/atrium-core/src/policy/v4/units.rs#L615-L630)) only unwraps bare `env CMD …`, so P2 produces no `value_flag` hooks for `tar`, `dev`'s `AsBefore` does not call `options::read_strings`, and `env_reads_more` does not trigger without `-S`/`--`/`a.b=1` (same class as `eval 'tar -cf/dev/sda x'`, noted in the handoff).
- **`env A=1 --split-string=echo rm -rf /` and `env - --split-string=echo rm -rf /`:** `scan_env` in `AsBefore` already continued parsing `-S`/`--split-string` after `A=1` and `-` (this change replicates it in `read_env_options` and extends it to `a.b=1` and nested `-S`; see Finding 3).
- **Substituted options (`env "$(echo -S)" 'sudo id'`, `env "$(echo -C)" / rm -rf x`)** and **user Deny rules on nested `env -S` commands**: already noted in the handoff.

## Checked and fine
- **Owned paths:** Only owned paths were changed by the worker (and `deny.rs` did not touch `GREP_BOOL_L`, `GREP_VAL_L`, or `grep_recursive`).
- **First reading (`check_as_before`):** Matches `origin/dev`'s `check_command_noting_cd` line by line; `check_as_before` runs to completion before `check_env_texts`, and Step 7 of `check_in_steps` runs after all 6 reserved shares are released so it cannot take budget from Steps 1–6.
- **Splitting & options basics:** `split_env_text` matches GNU and FreeBSD/Apple `env` on whitespace (` `, `\t`..`\r`), `'…'` (`\'`, `\\`), `"…"`, `\_`, `\t \n \r \f \v`, `\c`, `#`, `\ ` (macOS), empty words, and open quotes/trailing `\`. `env_long` covers GNU's long options and unambiguous prefixes; `read_env_options` covers GNU (`-i -0 -v -u -C -a -S`) and FreeBSD/Apple (`-P -L -U`) short options and clusters.
- **`env_reads_more`:** Covers `env` and command-substitution heads across all units (including `sh -c`, `eval`, `script -c`, `flock -c`, `find -exec`, `$(…)`, heredocs, and pipes), abbreviated `--s…`, short clusters containing `S`, `--`, and non-`is_name` assignments (`a.b=1`).
- **Cost & termination:** `split_env_text`, `glued_splits`, `show_vars`, `sets_known_names`, and `note_left_out` charge before work/allocation and stay linear (with `glued_splits` collapsing `-S-S…`, `--s=--s=…`, and doubted `-uS-uS…` in one pass, and quote-nested `-S` bounded logarithmically by `MAX_BYTES`).
- **Early ends & `unknown_tok_dangerous`:** `MAX_WRAPPERS = 12`, `MAX_CHOICES = 4` (via `choices_before.unwrap_or(choices)`), and piped `STDIN_SCRIPTS` (`make`, `at`, `batch`, `chroot`, `script`) are properly noted/checked.
- **Test hygiene:** No wall-clock timing checks, no subprocesses spawned, `Tmp` uses `CARGO_TARGET_TMPDIR`, and `(start, tilde)` are cleanly cleared when `read_env_argv` replaces `argv`.
