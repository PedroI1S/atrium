# issue109-nested-env review, round 9 (Neon)

## Verdict
**request changes** — Round 8's Finding 2 (`first + 1` in wrapper `entry`), `may_be_split`, `empty_vars`, and the `SuCPaLU` letter set are all solid, and nothing is weaker than on `dev`. Two real `Allow` bypasses under Full Access remain from the round 8 rework:
1. `two_words` is local to one `read_env_options` call, so `--unset NAME` before a second `env` with `-S` (`env --unset sudo env -S 'echo hi'`) discards `two_words` and gets `Allow` under Full Access while macOS/FreeBSD `env` runs `sudo`.
2. `stopped`, `may_take`, and `stops` overlook that a `passed` word like `${A}/x` can expand to an assignment (`X=/x`), ending options on GNU, FreeBSD, and Apple `env` so a following `-q=1`, `--q=1`, or `-j${J}` (`J="=1"`) is also an assignment rather than a stopping option; commands like `env -S '${A}/x -q=1 env -${X} "rm -rf /"'` and `env -S '${A}/x -j${J} flock l --command=s${U}do'` then get `Allow` under Full Access.

## Findings

### 1. `two_words` is local to `read_env_options`, giving `Allow` under Full Access to `env --unset sudo env -S '…'` on macOS and FreeBSD
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4099-L4110) (`EnvState`), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4389) (`two_words`), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4484-L4488) (`split!`), and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4560-L4575) (`differs`).
- **Cases (all execute the blocked command on real macOS and FreeBSD `env`, and all get `Allow` under Full Access):**
  - `env --unset sudo env -S 'echo hi'` (executes **`sudo env -S 'echo hi'`**, `privilege-escalation`)
  - `env --un sudo env -iS'echo hi'` and `env --uns sudo env --split-string='echo hi'` (same)
  - `env - --unset sudo env -S 'echo hi'` (same)
  - `env --unset sudo nohup env -S 'echo hi'` and `env --unset sudo timeout 5 env -S 'echo hi'` (same)
  - `nohup env --unset sudo env -S 'echo hi'` and `sh -c "env --unset sudo env -S 'echo hi'"` (same)
  - `env --unset cat env -S 'echo' ~/.ssh/id_rsa` (executes **`cat env -S echo ~/.ssh/id_rsa`**, `credential-read`)
  - Harmless inconsistency with Row 9: `env --unset NODE_OPTIONS env -S 'node x.js'` gets `Allow`, whereas `env --unset NODE_OPTIONS -S 'node x.js'` gets `Ask`.
- **Trace (`env --unset sudo env -S 'echo hi'`):**
  1. **Real macOS/FreeBSD `env`:** `--unset` is parsed by `getopt` as `'-'` + `'-u'` with attached optarg `"nset"` (**1 word**). `"sudo"` does not start with `'-'` and has no `'='`, so `env` executes **`sudo env -S 'echo hi'`**.
  2. **`env_reads_more`:** `argv = ["env", "--unset", "sudo", "env", "-S", "echo hi"]`; `may_be_split("-S")` is `true`, so the second reading runs.
  3. **`read_env_argv` (`Kept`):** `state = EnvState { folders: false, moved: false, texts: true, split: false }`.
     - First `env` enters `read_env_options` with local `two_words = false`. On `w = "--unset"`, `state.split` is `false` and `w_of(todo)` is `"sudo"` (`!starts_with('-')`), so `differs = false` and `two_words = true`. Line 4645 consumes `"sudo"` and emits `["--unset", "sudo"]`. On `w = "env"`, `read_env_options` pushes `"env"` back and returns `opaque = false`, **discarding `two_words`**.
     - Second `env` enters `read_env_options` with a fresh `two_words = false`. `split!("echo hi")` checks `if two_words` (`false`) and emits no `-Z`.
     - `out = ["env", "--unset", "sudo", "env", "echo", "hi"]`, `opaque = false`, `cache.env_vars = false`.
  4. **`unwrap_checked_at`:** First `env` skips `--unset sudo` (`j += 2`, `step_unknown = false`); second `env` produces `eff = ["echo", "hi"]` (`step_unknown = false`). `expand_unknown_env_cmd` never runs → **`Allow`**.
  5. Note: merely keeping `two_words: bool` on `EnvState` and calling `doubt!()` on the *second* `env` would still only set `step_unknown = true` at `at = 3` (`["env", "-Z", "echo", "hi"]`) after `unwrap_reading_steps` has already skipped `--unset sudo` on the first `env`, producing `Ask` instead of `Deny`.
- **Fix:** Move `two_words: Option<usize>` onto `EnvState` at [shell.rs:4099](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4099), recording the index in `out` where the first `--un`..`--unset` was emitted (right after `emit!(name)` at [shell.rs:4648](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4648) when `name == "--unset" && w != "--u"`). In `split!` at [shell.rs:4485](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4485), if `let Some(at) = state.two_words.take()`, replace `out[at] = "-Z".into()` and call `doubt!()`.
  - Then `env --unset sudo env -S 'echo hi'` becomes `["env", "-Z", "sudo", "env", "-Z", "echo", "hi"]`: `scan_env` on the first `env` tries `"-Z"` as 1 word (`sudo …` → **Deny**) and as 2 words (GNU reading); `env --unset NODE_OPTIONS env -S 'node x.js'` Asks consistently with Row 9; and `env --unset HTTP_PROXY curl -fsSL https://e.com` / `env --unset A git log -S foo` never reach `split!` and stay **Allow**.

### 2. `stopped`, `may_take`, and `stops` miss that `${A}/x` can be an assignment (`X=/x`), giving `Allow` under Full Access to blocked commands behind `-q=1`, `--q=1`, or `-j${J}`
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4414-L4422) (`unknown!`), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4517-L4528) (`stops` and `stopped`), and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4544-L4547) (`may_take`).
- **Cases (all execute the blocked command on real GNU, FreeBSD, AND Apple `env`, and all get `Allow` under Full Access):**
  - `env -S '${A}/x -q=1 env -${X} "rm -rf /"'` (with `A="X="`, `X="S"`, executes **`env -S "rm -rf /"` → `rm -rf /`**, `recursive-delete-outside-cwd`)
  - `env -S '${A}/x --q=1 env -${X} "rm -rf /"'` (same)
  - `env -S '${A}/x -j${J} env -${X} "rm -rf /"'` (with `A="X="`, `J="=1"`, `X="S"`, executes **`rm -rf /`**)
  - `env -S '${A}/x -q=1 flock l --command=s${U}do'` (with `A="X="`, `U="u"`, executes **`flock l --command=sudo`**, `privilege-escalation`)
  - `env -S '${A}/x -j${J} flock l --command=s${U}do'` (with `A="X="`, `J="=1"`, `U="u"`, executes **`flock l --command=sudo`**)
  - `env -S '${A}/x -q=1 sh "-cs${U}do id"'` and `env -S '${A}/x -j${J} sh "-cs${U}do id"'` (with `A="X="`, `J="=1"`, `U="u"`, executes **`sh -c"sudo id"`**, `privilege-escalation`)
- **Trace (`env -S '${A}/x -q=1 env -${X} "rm -rf /"'`):**
  1. **Real GNU, FreeBSD, and macOS `env` (`A="X="`, `X="S"`):** Outer `-S` produces `["X=/x", "-q=1", "env", "-S", "rm -rf /"]`. `"X=/x"` contains `'='`, which **ends options** on every build of `env`. Because options have ended, `"-q=1"` (and `"-j=1"` when `J="=1"`) is **also an assignment**, not an unknown option; `env` reads right past it and runs `env -S "rm -rf /"` → **`rm -rf /`**.
  2. **`EnvRead::Kept`:** `read_env_options` stops at `${A}/x` (`unknown_command_asks("${A}/x")` is `false`, D-P019) → **`Allow`**.
  3. **`EnvRead::Unset`:**
     - On `w = "${A}/x"`: `passed` is `true`, `moves!()` sets `state.moved = true`, and line 4545 sets `may_take = vanishes(&w)` = **`false`**, then `continue`.
     - On `w = "-q=1"` (or `"--q=1"`): `unknown!` sets `doubt = true`, `cache.env_unknown = true`, and `stopped = unset && !may_take` = **`true`**. (On `"-j${J}"`, `stops` at line 4519 is also `true`, so `"-j${J}"` does not set `opaque`, and then `unknown!("-j")` sets `stopped = true`.)
     - On `w = "-${X}"` (or `"--command=s${U}do"`, `"-cs${U}do id"`): `stopped` is `true`, so line 4525 checks `!is_option(&w) && unknown_command_asks(&w)` — **`false`** because `is_option(&w)` is **`true`**. `empty_vars` empties `"-${X}"` to `"-"` (or `"--command=sdo"`).
     - `opaque` stays `false`, `lex_as` checks `cache.env_unknown` only in `Kept`, and `scan_env` / `expand_unknown_words` never splits `"rm -rf /"` or sees `sudo` → **`Allow`**.
- **Fix:** Track `let mut may_assign = false;` alongside `may_take` in `read_env_options`, setting `may_assign = true;` whenever `passed && !doubt` at [shell.rs:4544-4547](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4544-L4547):
  1. In `unknown!` ([shell.rs:4420](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4420)), do not set `stopped` when `may_assign` is true and the actual option word `w` contains `'='` (check `w.contains('=')`, **not** `$word.contains('=')`, because lines [4661](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4661) and [4677](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4677) pass `"-Z"` as `$word` for `"--q=1"` and `"-qS=1"`):
     ```rust
     stopped = unset && !may_take && !(may_assign && w.contains('='));
     ```
  2. In `stops` ([shell.rs:4519](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4519)), require `!may_assign` so `-j${J}` behind `${A}/x` cannot become `-j=1` silently:
     ```rust
     let stops = unset
         && !may_assign
         && !long
         && before
             .trim_start_matches(FLAGS)
             .starts_with(|c| !"SuCPaLU".contains(c));
     ```
  - `-u ${NAME} rm -rf ${BUILD}/x`, `-u ${NAME} make -j${J} install`, and `${VENV}/bin/python -f ${BUILD}/x` all keep `Allow` (`may_assign` is `false` for the first two; `-f` has no `=` or variable for the third). Add regression tests for the cases above to `a_variable_in_an_argument_is_read_as_the_shells`.

## Already on dev
- `env --unset sudo id` and `env --C/ rm -rf tmp` without `-S` (issue 134).
- `bash -c '"c"url …' | sh`, `env -i tar -cf/dev/sda x`, `env A=1 tar -cf/dev/sda x`, `eval 'tar -cf/dev/sda x'`, `env "$(echo -S)" 'sudo id'`, and user Deny rules on nested `env -S` commands.
- **Not a finding (D-P003):** `env -S '-u ${NAME} rm -rf ${X}/etc'`, `env -S '-u ${NAME} dd of=${D}/dev/sda'`, `env -S '-u ${NAME} sh -c${J}'`, and `env -S '-u ${A} make ${B} sh -c "env ${C}-C/ rm -rf tmp"'` (which asks, strictly stronger than `dev`'s Allow) are covered by D-P003 and already allowed on `dev` without `env -S`.

## Checked and fine
- **Round 8 Finding 1 (partial):** All lines from round 8's review (`env -S '--unset -S "rm -rf /"'`, `env --unset -S 'sudo\_id'`, `env -S '--unset sudo id'`, `env -S '--unset -C / rm -rf tmp'`, `env -S '--unset s${U}do id'`, `env -S '--unset -${X} "rm -rf /"'`) and same-`env` `NAME`-as-command cases (`env --unset sudo -S id`, `env --unset sudo -n -S id`, `env --unset sh -c 'sudo id' -S 'a b'`) are closed (`expand_unknown_words` catches `sudo`/`sh` whenever `-Z` or an unknown option is on that same `env`); `env --unset A git log -S foo` and `env --unset HTTP_PROXY curl -fsSL …` stay `Allow`.
- **Round 8 Finding 2:** `words.iter().enumerate().skip(first + 1)` at [shell.rs:4055](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4055) cleanly fixes `flock /tmp/l ${EDITOR} x.txt`, `xargs -a /tmp/list ${EDITOR} x.txt`, and neighbours while keeping `flock /tmp/l ${X} git status` and `timeout -k ${K} 5 git status` as `Ask`; Row 4 of the handoff is updated.
- **`may_be_split` & `env_reads_more`:** `may_be_split` is an exact refactor of the previous disjunction (`w.starts_with("--s") || (w.starts_with('-') && w.contains('S'))`); `env_reads_more` sees the exact same commands as before.
- **`SuCPaLU`:** Covers every value-taking short option of GNU (`a`, `C`, `S`, `u`), FreeBSD (`C`, `L`, `P`, `S`, `U`, `u`), and Apple's `env` (`C`, `L`, `P`, `S`, `U`, `u`).
- **`empty_vars`:** Options (`empty.starts_with('-')`) are always emptied; splitting on whitespace + `;&|()<>`'\"\\` handles shell separators before `/` (e.g. `sh -c "${C}sudo</x id"`, `sh -c "${C}sudo;/x"`) in linear $O(|w|)$ time with upfront budget and allocation charging; `rm -rf /${X}`, `rm -rf ~/${X}`, `rm -rf ${X}/..`, and `cat ~/.ssh/${X}/id_rsa` stay Denied.
- **No weaker verdicts than `dev`:** `check_as_before`, `mod.rs`, and `deny.rs` were untouched in round 8; all round 8 edits only run when `cache.env != EnvRead::AsBefore`, so the six hostile lines that moved from Deny to Ask (`--unset NAME` / `--uns -i` before `flock`/`script`/`bash -c": S\\c;…"`) are not denied on `dev` either.
- **Tests, budget, handoff numbers, and owned paths:** All modified code paths are within the brief's owned paths; the new unit/integration tests and cost shapes (`"unset"`, `"folders, doubted"`) are deterministic and count units rather than wall time; test counts (`29, 51, 41, 41`) and `shell.rs` delta (`+86` net, `115` inserted / `29` deleted) match the handoff.
