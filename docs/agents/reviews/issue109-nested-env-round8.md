# issue109-nested-env review, round 8 (Neon)

## Verdict
**request changes** — both findings from round 7 are closed, the `u` exception in `Unset` doubt is sound, and nothing is weaker than on `dev`. Two real findings remain:
1. `--un`, `--uns`, `--unse`, and `--unset` (without `=`) are excluded from `differs` because `env_long` matches them, even though GNU consumes 2 words and macOS/FreeBSD consumes 1 word (`-` + `-u nset`). With `-S` in the line, this gives `Allow` under Full Access to always-blocked commands on real macOS and FreeBSD `env`.
2. In `read_env_argv`, the wrapper `entry` loop starts at `from` instead of `first + 1`, so wrapper options/operands before the variable (such as `/tmp/l` in `flock /tmp/l ${EDITOR} x.txt` or `/tmp/list` in `xargs -a /tmp/list ${EDITOR} x.txt`) make ordinary lines Ask under Full Access contrary to D-P019 — and Row 4 of the handoff gives the wrong reason for it.

## Findings

### 1. `--unset` (and `--un`, `--uns`, `--unse`) without `=` is excluded from `differs` by `env_long`, giving `Allow` under Full Access to always-blocked commands with `-S` on macOS and FreeBSD
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4487) and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4551-L4572) (`read_env_options`), [issue109_nested_env.rs](../../../crates/atrium-core/tests/issue109_nested_env.rs#L1129-L1130), and [issue109-nested-env.md](../../../docs/agents/handoffs/issue109-nested-env.md#L31).
- **Cases (all execute the blocked command on real macOS/FreeBSD `env`, and all get `Allow` under Full Access except the last which gets `Ask:Unread` instead of `Deny`):**
  - `env -S '--unset -S "rm -rf /"'` (executes **`rm -rf /`**, `recursive-delete-outside-cwd`)
  - `env -S '--un -S "sudo id"'` (executes **`sudo id`**, `privilege-escalation`)
  - `env --unset -S 'sudo\_id'` and `env --unset -S 'rm\_-rf\_/'` (executes **`sudo id`** / **`rm -rf /`**)
  - `env - --unset -S 'sudo\_id'` (executes **`sudo id`**)
  - `env -S '--unset sudo id'` (executes **`sudo id`**)
  - `env -S '--unset s${U}do id'` (with `U=u`, executes **`sudo id`**)
  - `env -S '--unset -${X} "rm -rf /"'` (with `X=S`, executes **`rm -rf /`**)
  - `env -S '--unset -C / rm -rf tmp'` (FreeBSD executes `chdir("/")` + **`rm -rf tmp`**, `recursive-delete-outside-cwd`; gets `Ask:Unread` instead of `Deny`)
- **Trace (`env -S '--unset -S "rm -rf /"'`):**
  1. **Real macOS/FreeBSD `env`:** Outer `-S` splits into `["--unset", "-S", "rm -rf /"]`. `getopt` reads `"--unset"` as `'-'` (clear env) + `'-u'` with attached optarg `"nset"` (**1 word**), then reads `"-S"` `"rm -rf /"` and executes **`rm -rf /`**.
  2. **`read_env_options` (`Kept`):** On `w = "--unset"`, `dash_is_a_flag("--unset")` is `true`, **but** `env_long("--unset", m)` returns `Some("--unset")`, so `differs` at [shell.rs:4487](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4487) is `false`. Execution reaches [shell.rs:4564](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4564) (`("--unset" | "--chdir" | "--argv0", None)`), where `value!()` consumes `"-S"` as `--unset`'s argument (**2 words**, GNU's reading only). The remaining word `"rm -rf /"` is taken as a single command name, with `opaque = false` and `env_vars = false` → **`Allow`**.
  3. On `env -S '--unset s${U}do id'`, `value!()` likewise swallows `"s${U}do"` in both `Kept` and `Unset` without checking `unknown_command_asks` → **`Allow`**.
  4. By contrast, `--u` (both GNU and macOS/FreeBSD take 2 words), `--u=…`..`--unset=…` (both take 1 word), and `--v` (GNU prints version and exits; macOS/FreeBSD treats it as `-` + `-v` and runs the rest, which `read_env_options` checks) have no 1-vs-2 word divergence; `--i` is ambiguous (`env_long` returns `None`, so `differs` is already `true`); all other prefixes in `env_long` fail `getopt` on macOS/FreeBSD.
- **Fix:** Treat `--un`, `--uns`, `--unse`, and `--unset` (without `=`) as `differs` at [shell.rs:4487](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4487):
  ```rust
  let differs = (doubt || !ended)
      && dash_is_a_flag(&w)
      && env_long(&w, m).is_none_or(|f| f == "--unset" && w != "--u");
  ```
  - In `Kept`, `--un`..`--unset` then enters `doubt!()`: `-S` texts behind it are split and denied (`env -S '--unset -S "rm -rf /"'`, `env --unset -S 'sudo\_id'`), commands behind it are tried and denied (`env -S '--unset sudo id'`, `env -S '--unset -C / rm -rf tmp'`), and variable/harmless lines ask (`env -S '--unset s${U}do id'`, `env --unset NODE_OPTIONS -S 'node x.js'`, which runs `NODE_OPTIONS` on macOS and belongs in handoff Row 9).
  - `--unset=NODE_OPTIONS` (`f != "--unset"`) and `--u` (`w == "--u"`) stay `Allow`, and in `Unset` `doubt` (`env -S '-u ${N} git ${X} --unset'`) `!unsets()` already prevents an unnecessary Ask.
  - Update the test at [issue109_nested_env.rs:1129](../../../crates/atrium-core/tests/issue109_nested_env.rs#L1129), add regression tests for the bypasses above, and move `env --unset NODE_OPTIONS -S 'node x.js'` to Row 9 of the handoff.

### 2. Wrapper `entry` includes words before `first`, making `flock /tmp/l ${EDITOR} x.txt` (and other wrappers with `/`-paths before a variable command) Ask contrary to D-P019 — and Row 4 of the handoff gives the wrong reason
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4005-L4036) (`read_env_argv`) and [issue109-nested-env.md](../../../docs/agents/handoffs/issue109-nested-env.md#L9-L14).
- **Cases (unexpectedly `Ask:Exhausted` under Full Access despite D-P019):**
  - `env -S 'flock /tmp/l ${EDITOR} x.txt'` (whereas `env -S 'flock l ${EDITOR} x.txt'` is `Allow`!)
  - `env -S 'flock /tmp/l ${VIRTUAL_ENV}/bin/python x.py'`
  - `env -S 'xargs -a /tmp/list ${EDITOR} x.txt'` (whereas `env -S 'xargs -a list ${EDITOR} x.txt'` is `Allow`)
  - `env -S 'time -o /tmp/t ${EDITOR} x.txt'`
- **Trace (`env -S 'flock /tmp/l ${EDITOR} x.txt'`):**
  1. `out = ["env", "flock", "/tmp/l", "<VAR>EDITOR<END>", "x.txt"]`, `from = 2`, `command = 3`, `first = 3`.
  2. `later = &out[first + 1..]` is `["x.txt"]` (no variable at all), so `carried` (`flock` / `script` `-c`) does **not** set `opaque`.
  3. At [shell.rs:4017](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4017), `for (k, w) in words.iter().enumerate().skip(from)` starts at `from` (`2`), pushing `"/tmp/l"` into `entry = ["env", "/tmp/l", "x.txt"]`.
  4. `unknown_tok_dangerous("/tmp/l")` in [deny.rs:835](../../../crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L835) returns `true` solely because `"/tmp/l"` starts with `'/'`.
  5. Row 4 of [issue109-nested-env.md](../../../docs/agents/handoffs/issue109-nested-env.md#L14) incorrectly claims `env -S 'flock /tmp/l ${EDITOR} x.txt'` asks because `flock` takes `-c` / a later word has a variable inside it; this also inflates the "75 with `flock` and a variable" count at [line 9](../../../docs/agents/handoffs/issue109-nested-env.md#L9).
- **Fix:** Start the `entry` loop at `first + 1` instead of `from` at [shell.rs:4017](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4017) (matching `later = &out[first + 1..]` on line 4006; words before the first movable variable are already consumed as the wrapper's own options/operands and cannot be shifted into command position by `first`):
  ```rust
  for (k, w) in words.iter().enumerate().skip(first + 1) {
  ```
  Add `env -S 'flock /tmp/l ${EDITOR} x.txt'`, `env -S 'flock /tmp/l ${VIRTUAL_ENV}/bin/python x.py'`, and `env -S 'xargs -a /tmp/list ${EDITOR} x.txt'` to `full_access_allows`, remove `flock /tmp/l ${EDITOR} x.txt` from Row 4 of the handoff, and re-measure the Row 4 / ordinary-line counts.

## Already on dev
- `env --unset sudo id` and `env --C/ rm -rf tmp` without `-S` (already tracked for issue 134).
- `bash -c '"c"url …' | sh`, `env -i tar -cf/dev/sda x`, `env A=1 tar -cf/dev/sda x`, `eval 'tar -cf/dev/sda x'`, `env "$(echo -S)" 'sudo id'`, and user Deny rules on nested `env -S` commands.
- **Not a finding (D-P003):** `env -S 'flock l "${V}/x;sudo id"'` (where `V="-c"` turns the word into `-c/x;sudo id`) stays `Allow` after commit `31969837` because `dev` already allows `flock l "$V/x;sudo id"` in the same form without `env -S`.

## Checked and fine
- **Round 7 findings closed:** `env --- -S 'sudo\_id'`, `----`, `-i-`, `-i-S'sudo\_id'`, and the dash-run quadratic cost are all closed (`dash_is_a_flag` + `glued_splits` are linear $O(N)$); `--iSsudo`, `--Srm`, `--iS"c"url … | sh`, `--C/ rm -rf tmp`, and `--C ~ cat .ssh/id_rsa` in `Unset` doubt all Ask via `differs && !unsets()`.
- **`u` exception in `Unset` doubt:** When `differs` is true and `w.trim_start_matches(FLAGS).starts_with('u')`, macOS/FreeBSD only unsets an environment variable (no split, no chdir, no argv0) and GNU rejects it; `read_env_options` still checks every following word for `asks_in_doubt`, `!plain`, and `differs`, and `expand_unknown_words` tries every command behind it.
- **D-P019 & wrapper step (`k <= command`):** `UNKNOWN_COMMAND_ASKS` is cleanly removed; whole-variable and `${V}/…` commands pass while `Unset` still checks `/bin/x` (`k <= read_to`) when `V` is empty and `entry` checks all words behind `${V}/x` (`k > command`) in case `V` is an option.
- **No weaker verdicts than `dev`, budget, early ends, tests & hygiene:** `check_as_before` matches `origin/dev` line for line; lines without `env` pay zero call budget; `i48_steps_are_noted_only_when_one_is_left_out` and `a_denied_line_stays_denied_when_the_budget_ends` test their claimed behaviors; `folders_are_known` only allows `HOME`/`PWD` at path start in the first unmutated command; no dead code left behind; all changed files are within owned paths (aside from agent docs); test counts (27, 51, 41, 41) and line delta (-17 in `shell.rs`) match the handoff.
