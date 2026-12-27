# issue109-nested-env review, round 12 (Neon)

## Verdict
**request changes** — The `EnvRead::Taken` redesign cleanly closes all four findings of round 11 (and drops the fragile lookahead helpers while shrinking `shell.rs` + `mod.rs` by 35 lines), the queue ordering and budget handling are sound, and nothing is weaker than on `dev`. Auditing the new code turns up **three findings**, all giving `Allow` under Full Access to blocked commands executed by real `env` (two of them regressions from rounds 9–10):
1. **Regression from round 10:** `carried` in `read_env_argv` only checks `base(w, m)` and does not resolve `substituted_program_at`, so `hides_none` skips `-csudo` / `-c${U}` behind `"$(which script)"` (`env -S "\"$(which script)\" /tmp/f \${V}/x -csudo"` → **Allow**).
2. `TEXT` in `unknown_command_asks` (and `hides_none`) omits `\r`, `\v` (`\x0b`), and `\f` (`\x0c`) — the other three `isspace()` blanks that `split_env_text` and real GNU/FreeBSD/Apple `env -S` both emit and split on — and `unknown_command_asks` misses a second variable supplying a blank inside `behind` (`env -S '${B}Srm\r-rf\r/etc'`, `env -S '${B}Srm${C}/etc'` → **Allow**).
3. **Regression from round 9:** `may_be_taken` does not resolve `substituted_program_at`, while `read_env_argv` does and sets `fixed` on `takes_no_path` wrappers (`env -S '${A} "$(which nohup)" ${V}/tmp sudo id'` → **Allow**).

## Findings

### 1. Regression from round 10: `carried` misses command-substituted `script`/`flock`, letting `hides_none` skip `-csudo` as `Allow`
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3972-L3995) and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4054-L4066).
- **Cases (all got `Ask` in rounds 9–10 and get `Allow` under Full Access now):**
  - `env -S "\"$(which script)\" /tmp/f \${V}/x -csudo"` (on Linux util-linux `script`, with `V="-O"` or `V="-t"`: the outer shell expands `$(which script)` → `/usr/bin/script`, `\"` → `"`, `\$` → `$`; `env -S` produces `["/usr/bin/script", "/tmp/f", "-O/x", "-csudo"]`; `script` logs to `/x` and runs **`sudo`**, `privilege-escalation`)
  - `env -S "\"$(which script)\" /tmp/f \${V}/x -cs\${U}do"` (`V="-O"`, `U="u"` → runs **`sudo`**)
  - `env -S "\"$(which script)\" /tmp/f \${V}/x -c\${U}"` (`V="-O"`, `U="sudo"` → runs **`sudo`**; `carried == false` also skips `asks_in_doubt` on `-c${U}`)
  - Same with `"$(echo script)"`, `"$(command -v script)"`, `"$(type -p script)"`, ``"`which script`"``, or `flock` in place of `script`.
- **Trace (`env -S "\"$(which script)\" /tmp/f \${V}/x -csudo"`):**
  1. `AsBefore`: `unwrap_reading_steps` resolves `$(which script)` → `script`, skips `/tmp/f`, stops at `${V}/x` → `Allow`.
  2. `Kept` / `Unset`:
     - `split_env_text` produces `["$(which script)", "/tmp/f", "\u{FDD0}V\u{FDD2}/x", "-csudo"]`.
     - In `read_env_argv` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3972-L3995)), `substituted_program_at("$(which script)", ...)` returns `Some("script")`, so `b = "script"`, `wrapped = Some(2)` (`from = 2`), `pass_wrapper("script")` consumes `/tmp/f`, `unsure = true`, `fixed = None`, and the loop breaks at `${V}/x`.
     - `unwrap_checked_at` resolves `$(which script)` → `script`, giving `command = 3`, `first = Some(3)` (`first == command`).
     - At [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4054-L4056), `carried` inspects only `base(w, m)` on `out[from - 1..]`; `base("$(which script)", m)` is `"$(which script)"` ≠ `"script"`, so **`carried = false`**.
     - At [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4061-L4064), `hides_none = !carried && first == command && a_path_from_a_variable(&out[first])` is **`true`**, so `options` skips `"-csudo"`, leaving `entry = ["env"]` → **`Allow`** (in round 10 `971b9c9b`, `entry` kept `"-csudo"` → **`Ask`**).
- **Fix:** Track `let mut carried = false;` in `read_env_argv`'s wrapper loop where `b` is already resolved from `substituted_program_at` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3994)):
  ```rust
  carried |= any_env && matches!(&*b, "flock" | "script");
  ```
  and OR it with the existing `out[from - 1..]` scan at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4054-L4056).

### 2. `TEXT` misses `\r`, `\v`, `\f` and `unknown_command_asks` misses a second variable supplying a blank behind `${B}S...`
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3806-L3822) and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4061-L4066).
- **Cases (all execute the blocked command on real GNU, FreeBSD, and Apple `env`, and all get `Allow` under Full Access):**
  - `env -S '${B}Srm\r-rf\r/etc'` (`B="-"` → outer `-S` converts `\r` into `0x0d` inside the single word `"-Srm\r-rf\r/etc"`, then `-S` splits on `isspace('\r')` and runs **`rm -rf /etc`**, `recursive-delete-outside-cwd`)
  - `env -S '${B}Srm\v-rf\v/etc'` and `env -S '${B}Srm\f-rf\f/etc'` (`B="-"` → runs **`rm -rf /etc`**)
  - `env -S '${B}Ssudo\r/x'` (`B="-"` → runs **`sudo /x`**, `privilege-escalation`)
  - `env -S '${B}=rm\r-rf\r/etc'` (`B="--split-string"` → GNU `env` runs **`rm -rf /etc`**)
  - `env -S '${A} -u ${B}Srm\r-rf\r/etc'` (`A="-u"`, `B="-"` → runs **`rm -rf /etc`**)
  - `env -S '${B}Srm${C}/etc'` (`B="-"`, `C=" -rf "` → outer `-S` produces `"-Srm -rf /etc"`, inner `-S` runs **`rm -rf /etc`**; same for `env -S '${B}Ssudo${C}/x'` with `C=" "` and `env -S '${B}=rm${C}/etc'` on GNU `env`)
  - (Also `hides_none` uses `TEXT`: `env -S 'time ${V}/x -c"cat\ry"'` skips `-c"cat\ry"` unlike `env -S 'time ${V}/x -c"cat y"'`.)
- **Trace (`env -S '${B}Srm\r-rf\r/etc'`):**
  1. `AsBefore`: one word `${B}Srm\r-rf\r/etc` (`base` = `"etc"`) → `Allow`.
  2. `Kept`: `split_env_text` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3648-L3652)) emits `"\u{FDD0}B\u{FDD2}Srm\r-rf\r/etc"`. In `unknown_command_asks`, `var_fills_a_name` is `false` (because `/etc` ends in non-empty `"etc"`), and `behind.contains(TEXT)` is **`false`** because `TEXT` is `[' ', '\t', '\n', '\\']` while `split_env_text` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3615)) and real `env -S` split on all six `' ' | '\t'..='\r'` blanks → `opaque = false` → `Allow`.
  3. `Unset`: `passed = true` (`!var_fills_a_name`), `todo` is empty (`env_takes = false`), `out = ["env"]` → **`Allow`**.
  4. For `env -S '${B}Srm${C}/etc'`, `behind` is `"Srm\u{FDD0}C\u{FDD2}/etc"` (no `TEXT` char) and `var_fills_a_name` sees `tail = "/etc"` (`false`) → **`Allow`**.
- **Fix:**
  1. Expand `TEXT` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3806) to include all six `env -S` blanks (fixing both `unknown_command_asks` and `hides_none`):
     ```rust
     const TEXT: [char; 7] = [' ', '\t', '\n', '\x0b', '\x0c', '\r', '\\'];
     ```
  2. In `unknown_command_asks` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3818)), also treat a second variable in `behind` (when `!behind.starts_with('/')`) as possibly supplying a blank:
     ```rust
     let text = !behind.starts_with('/') && (behind.contains(TEXT) || behind.contains(VARS));
     ```
     Ordinary paths (`"${D}/a b"`, `"${D}/${SUB}/tool"`, `${B}-x/bin/node`) still pass.

### 3. Regression from round 9: `may_be_taken` does not resolve `substituted_program_at`, giving `Allow` to `env -S '${A} "$(which nohup)" ${V}/tmp sudo id'`
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4441-L4447), [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4646), and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3972-L3995).
- **Cases (all run the blocked command on real GNU, FreeBSD, and macOS `env`, all got `Ask` in round 9 `21e36ef4`, and all get `Allow` under Full Access now):**
  - `env -S '${A} "$(which nohup)" ${V}/tmp sudo id'` (`A="-u"`, `V="X="` → `env -u "$(which nohup)" X=/tmp sudo id` → runs **`sudo id`**, `privilege-escalation`; `A="-a"` on GNU or `A="-P"` with `/usr/bin/sudo` on FreeBSD/macOS does not even call `unsetenv`)
  - `env -S '${A} "$(which nohup)" ${V}/tmp s${U}do id'` (`A="-u"`, `V="X="`, `U="u"` → runs **`sudo id`**)
  - `env -S '${A} "$(which nohup)" ${V}/tmp env -${X} "rm -rf /"'` (`A="-u"`, `V="X="`, `X="S"` → runs **`rm -rf /`**)
  - Same with `"$(echo nohup)"`, `"$(command -v nohup)"`, `"$(type -p nohup)"`, ``"`which nohup`"``, and with any other `takes_no_path` wrapper (`nice`, `setsid`, `command`, `builtin`, `busybox`, `toybox`, `unbuffer`, `arch`, `ionice`).
- **Trace (`env -S '${A} "$(which nohup)" ${V}/tmp sudo id'`):**
  1. `Kept`: stops at `${A}` (`own_words` empty) → `Allow`, returns `Some(EnvRead::Unset)`.
  2. `Unset`:
     - `read_env_options` pops `${A}` and checks `may_be_taken("$(which nohup)", m)` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4646)). `base("$(which nohup)", m)` is `"$(which nohup)"`, so `unwraps(...)` returns **`false`** and **`cache.env_takes` stays `false`**.
     - `read_env_options` stops at `"$(which nohup)"` and pushes it back.
     - `read_env_argv` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3972-L3995)) calls `substituted_program_at("$(which nohup)", ...)` → `Some("nohup")`, sees `takes_no_path("nohup") == true`, and sets **`fixed = Some(2)`**.
     - Line 4048 filters `k = 2` (`${V}/tmp`) out of `movable`, and `empty_vars` keeps `${V}/tmp` → **`Allow`**.
  3. `Taken`: **never runs** because `cache.env_takes == false`.
- **Fix:** Pass `depth` into `read_env_options` and resolve `substituted_program_at` in `may_be_taken` just as `read_env_argv` does:
  ```rust
  fn may_be_taken(w: &str, depth: u8, cache: &mut LexCache, m: &mut ComputeBudget) -> bool {
      let name = if has_command_substitution(w, m) {
          substituted_program_at(w, depth, cache, m)
      } else {
          None
      };
      w.is_empty()
          || w.starts_with('-')
          || w.contains('=')
          || w.contains(VARS)
          || unwraps(&base(name.as_deref().unwrap_or(w), m))
  }
  ```

## Already on dev
- `env --unset sudo id`, `env --unset sudo env -S 'echo hi'`, and `env --C/ rm -rf tmp` (issue 134).
- `bash -c '"c"url …' | sh`.
- **Not findings (D-P003 / D-P019, already allowed on `dev` without `env -S`):** `env -S '${A} make -S "rm -rf /"'` and `env -S '${A} find -S "rm -rf /"'` (`A="-u"` taking a plain word before `-S`, same class as `${A} make sudo id`), and `env -S '${A} "sudo id"'` (`A="-S"`, whole variable as `-S`).

## Checked and fine
- **Round 11's four findings:** All closed for the review's lines and neighbours (`-- -${B}`, `B=1 -${B}`, `-- --sp${B}`, `nohup ${V}/tmp`, `-u -S ""`, `${B}S"sudo id"`, `${B}="rm -rf /"`, `${B}nset -q`, `${B}split-string`).
- **`EnvRead::Taken` and reachability:**
  - Verified hand-traced rows behind `${A}` for `A = -u, -C, -P, -a, -S, -i, -, --, X=1` across options, clusters, empty/glued/quoted `-S` texts, `--`, assignments, `${B}`, `-${B}`, wrappers, `/usr/bin/nohup`, and a second `env`.
  - When `state.moved` is already `true` before `${A}` (a second variable in the same `env` or across chained `env`s), `moves!()` enters `doubt` with `stopped = false`, which still denies every plain command behind `-Z` and asks on partial variables and non-plain `-S` texts.
  - Multi-command lines (`;`, `&&`, `|`) and nested `env` inside `sh -c`, `find -exec`, `xargs`, `$(…)`: `EnvState` is per `read_env_argv` call while `cache.env_vars`/`cache.env_takes` persist across `lex_depth_cached`; a nested `env` only exposed in `Taken` with a second variable triggers `moved.count() > 1 && any(|u| u.pipe != 0 || u.level > 0)` in `lex_as` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L739-L740)).
  - `Kept` overflow/exhaustion in `check_env_text`: `note_unread` records `TooLarge`/`Exhausted` (asking or denying), and `finish(m)?` triggers `check_on_reserve` on budget exhaustion.
- **Queue (`env_texts`, `check_env_text`, `check_in_steps`):**
  - `pop_front()` followed by `extend(Option)` never grows `VecDeque` past its charged initial capacity.
  - `finish` runs in every path of `check_command_noting_cd` (including if `env_texts` exhausts allocation on the first item) and `check_env_text`.
  - `continue` on `a.overflow` in `check_in_steps` ([mod.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L807-L809)) matches the old inner `break`: it skips enqueueing `a.env_next` for that line while continuing to the remaining queued items.
- **`hides_none` on `time`, `xargs`, `exec`, `stdbuf`, `caffeinate`, `sandbox-exec`:** None of these six takes an option that executes a command; credential/Atrium paths attached to options (`-a~/.ssh/id_rsa`, `--output=...`) are already extracted by `words::walk`'s `FromArgv`, and any non-option command word behind the options stays in `entry` (`unknown_words_could_be_dangerous`). (Only `carried` missing `$(which script)`/`$(which flock)` and `TEXT` missing `\r`/`\v`/`\f` broke it — Findings 1 and 2.)
- **No weaker verdicts than `dev`, dead code, tests, comments, handoff, owned paths:** `check_as_before` is unchanged; all removed round-10 helpers (`took`, `may_take`, `takes_the_next`, `holds_a_text`, `shifted_value!`, `is_an_option_of_env`, `one_word`, `check_env_texts`) are completely gone; `i109_the_third_reading_waits_for_the_others`, `i48_steps_are_noted_only_when_one_is_left_out`, and `a_denied_line_stays_denied_when_the_budget_ends` are deterministic and test what they claim; all test counts (`35`, `52`) and line deltas (`shell.rs` +75/-124, `mod.rs` +58/-44, `deny.rs` +6/-6) match the handoff; all changed code files are within the brief's owned paths.
