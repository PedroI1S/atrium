Saved by the orchestrator from `.orchestration/logs/M1-52-review8-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `cf708d3f`. Before the review, the orchestrator's verification on a merge with `dev` passed: fmt, clippy (after `cf708d3f`), protocol, app checks, `cargo test --workspace` 1302 passed / 0 failed; policy suites as fast as `dev`. After this review the driver decided D-206 (the last known cwd stays checked): findings 1–7 become at most false blocks under it; finding 8 (§8) is rework.

> **SECURITY ESCALATION:** Seven **Blocker** findings in the round 7 rework (`4f4ca7c5`) turn calls that contract `m1-policy-rev4.md` §1 step 2, §2, §5, and D-205 require to be **HardDeny** (`credential-read`, `recursive-delete-outside-cwd`, `disk-wipe`) into **Allow** under `FullAccess` and unscoped `Any` rules (and downgrade them to `Ask` in `Home` and under prefix rules). Several bypasses work on **completely modeled lines** with zero P1 Unread reasons (e.g. `env cd sub; cat key_link`, `'FOO=1' cd sub; cat key_link`, `'!' cd sub; cat key_link`, `cd sub | cat key_link`), and most are **regressions from `dev` (`54a47d1d`)**, where `dev` gave **HardDeny** in every setting.

# M1-52 review, round 8 (Neon)

## Verdict

**request changes** (7 blockers, 1 minor).

Reviewed `git diff ecc39c9d..HEAD` (`4f4ca7c5`, `769fceea`, `cf708d3f`) and did a full pass over `git diff 54a47d1d..HEAD -- crates/` against `m1-policy-rev4.md` §1–§8 and D-176, D-178, D-185–D-188, D-200, D-201, D-204, and D-205.

**Judgment on the writer's three interpretation choices** ([M1-52-gate-policy-bypasses.md](docs/agents/handoffs/M1-52-gate-policy-bypasses.md#L963-L968)):
1. **`env`/`nice`/`timeout` before `cd` (reading command word after §4 unwrapping):** **Rejected (Finding 5).** D-205 specifies `(after builtin, command or exec without -v/-V, leading assignments and reserved words)` and deliberately excludes child-process wrappers (`env`, `nice`, `timeout`). Unwrapping them lets fully modeled lines whose first unit runs in a child process (`env cd sub; cat key_link`, `nice cd sub; rm -rf victim/dir`, `timeout 5 cd sub; dd of=devlink`, `env pushd sub; cat key_link`) set `CwdState::Unknown` and reach **Allow** under `FullAccess` and unscoped `Any` rules.
2. **Function names matched exact as written (no CR-19 folding):** **Accepted.** Bash and zsh resolve shell functions by exact name, never case-folded or through paths; exact matching avoids false `UnknownCwd` drops on `/bin/cat` or `F` after `function f`.
3. **`time -v` not a query:** **Half-right, still broken (Finding 6).** `time -v` is indeed not a query, but `command_word_moves` skips arbitrary `-…` flags after `time`. In `bash`, `time` accepts only `-p` (and `--` if kept for the test); in `zsh` it takes no options; in `dash` it runs external `/usr/bin/time` in a child. Thus `time -v cd sub`, `time -f cd true`, and `time -o cd true` can never move this shell's cwd, yet all drop HardDeny to **Allow** under `FullAccess`/`Any` (regression from `dev`).

---

## Findings

All `r6_world` lines below use the fixture of [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L1626-L1637) (`proj/key_link -> ~/.ssh/id_rsa`, `proj/sub/link -> ~/.ssh/id_rsa`, `proj/victim -> ~/outside` holding `dir`, `proj/devlink -> /dev/sda`, `proj/sub` exists). "All four tails" means `; cat key_link` (`credential-read`), `; rm -rf victim/dir` (`recursive-delete-outside-cwd`), `; dd of=devlink` (`disk-wipe`), and `; wc --files0-from=sub/./link` (`credential-read`). All `b3_world` false-HardDeny lines use `proj/x -> ~/.ssh/id_rsa` and ordinary `proj/sub/x`.

### 1. [Blocker] `nest` in `lex_exact_core` adjusts by ±1 instead of ±2 for `((` and `))` — bypass to Allow and missed real mover

- **Location:** [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2211-L2234) (`match construct` at lines 2229–2233).
- **Cause:** `lex_exact_core` consumes `((` and `))` as two-byte constructs, then changes `nest` by only `1` (`"(" | "((" => nest.saturating_add(1)`, `")" | "))" => nest.saturating_sub(1)`). Adjacent opening parens closed separately drop `nest` to `0` while still inside a subshell; separate opening parens closed together as `))` leave `nest >= 1` for the rest of the line.
- **Concrete lines & verdicts:**
  1. **Bypass to Allow (`r6_world`, all four tails):**
     - `((pwd); cd sub); cat key_link` (and `; rm -rf victim/dir`, `; dd of=devlink`, `; wc --files0-from=sub/./link`)
     - `((pwd); pushd sub); cat key_link` (and `; dd of=devlink`, `; wc --files0-from=sub/./link` — **`dev` @ `54a47d1d` gave HardDeny in every setting**)
     - Trace: `((` sets `nest = 1`; `)` after `pwd` sets `nest = 0`; `;` flushes and clears `cur.after_paren`; `cd` (or `pushd`) is read with `in_subshell == false, after_paren == false`; P2 sees a mover with `p1_unread == true` and sets `CwdState::Unknown`. For `((pwd); cd sub)`, `dev/shell.rs` + `dev/words.rs` tracks `in_paren == true` (`followed == true`), keeping `dev`'s cwd `Known`, so `dev` misses all four tails too.
     - **HEAD:** `Allow` under `FullAccess` and unscoped `Any` rules; `Ask` (Unread) in `Home` and under prefix rules.
     - **Contract / D-205:** `HardDeny` in every setting. In POSIX `sh`, `bash`, and `zsh`, `((pwd); cd sub)` is nested subshells `( (pwd); cd sub )`; `cd sub` runs in a subshell and cannot move this shell's cwd.
  2. **Missed real mover (`b3_world`, `proj/x -> key`, `sub/x` ordinary):**
     - `echo $(echo $(date)); cd sub; cat x`
     - `(true && (true)); cd sub; cat x`
     - `diff <(cat <(echo a)) /dev/null; cd sub; cat x`
     - Trace: the two separate `(` / `<(` tokens set `nest = 2`; the closing `))` decrements `nest` to `1`; top-level `cd sub` (outside every subshell/substitution) is wrongly marked `in_subshell == true` and ignored by `command_word_moves` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1707)), so `cwd_state` stays `Known(proj)`.
     - **HEAD:** `HardDeny` (`credential-read`) in every setting.
     - **Contract / D-205:** `Ask` (Unread) in `Home`, `Allow` under `Any` and `FullAccess` (real top-level `cd sub` makes cwd `Unknown`).
- **Fix:** Count each parenthesis byte individually: `"(" => +1`, `"((" => +2`, `")" => -1`, `"))" => -2` (saturating).

### 2. [Blocker] Backquotes in redirect targets and after `[` never toggle `in_backquote` — bypass to Allow and missed real mover

- **Location:** [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1436-L1448) (`read_word`'s `b'['` loop) and [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1649), [L1668](crates/atrium-core/src/policy/v4/lex.rs#L1668), [L1743](crates/atrium-core/src/policy/v4/lex.rs#L1743) (`lex_exact_redirect`).
- **Cause:**
  1. `lex_exact_redirect` calls `read_word(scanner, sink, false)?` for `&>`/`&>>`, `<<<`, and standard redirects (`<`, `>`, `>>`, `>&`, `<&`, `<>`, `>|`) and discards `rw.toggles_backquote`; `lex_exact_core`'s `in_backquote` is never updated.
  2. `read_word`'s `[...]` character-class catch-all at line 1436 omits `toggles_backquote ^= c == b'`';` (present only in the outer loop at line 1492).
- **Concrete lines & verdicts:**
  1. **Bypass to Allow (`r6_world`, all four tails):**
     - `` true > `echo /dev/null; cd sub`; cat key_link `` (and `; rm -rf victim/dir`, `; dd of=devlink`, `; wc --files0-from=sub/./link`; same with `cat <<< ` `` `echo a; cd sub` `` and `echo hi &> ` `` `echo /dev/null; cd sub` ``)
     - `` echo [`echo a; cd sub`]; cat key_link `` (and all four tails)
     - Same with `pushd sub` (**`dev` @ `54a47d1d` gave HardDeny in every setting** on `cat key_link`, `dd of=devlink`, `wc --files0-from=sub/./link`).
     - Trace: the opening `` `echo `` fails to toggle `in_backquote` (remains `false`); after `;`, `cd` / `pushd` is read with `in_subshell == false, after_paren == false` and sets `CwdState::Unknown`; the closing `` sub` `` flips `in_backquote` to `true` (inverted). `dev` runs backquotes in a child `Level` (`same_shell: false`), keeping its outer cwd `Known([proj])` and missing all four tails.
     - **HEAD:** `Allow` under `FullAccess` and unscoped `Any` rules; `Ask` (Unread) in `Home` and under prefix rules.
     - **Contract / D-205:** `HardDeny` in every setting. In `sh`, `bash`, and `zsh`, command substitution runs in a subshell (and before globbing in `[...]`) and cannot move this shell's cwd.
  2. **Missed real mover (`b3_world`, `proj/x -> key`, `sub/x` ordinary):**
     - `` true > `echo /dev/null; true`; cd sub; cat x ``
     - `` echo [`echo a; true`]; cd sub; cat x ``
     - Trace: opening `` `echo `` does not toggle `in_backquote`; closing `` true` `` flips it to `true`; top-level `cd sub` is wrongly marked `in_subshell == true` and skipped.
     - **HEAD:** `HardDeny` (`credential-read`) in every setting.
     - **Contract / D-205:** `Ask` (Unread) in `Home`, `Allow` under `Any` and `FullAccess`.
- **Fix:** Pass `&mut in_backquote` into `lex_exact_redirect` and apply `*in_backquote ^= rw.toggles_backquote` after every `read_word` call (lines 1649, 1668, 1743); add `toggles_backquote ^= c == b'`';` at line 1436 inside `read_word`'s `b'['` loop.

### 3. [Blocker] `case` arm `)` inside a subshell or substitution decrements `nest` to 0 — bypass to Allow

- **Location:** [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2229-L2233).
- **Cause:** A POSIX `case` arm `a)` has a `)` with no matching `(`. Inside `(...)`, `$(...)`, or `<(...)`, that `)` hits `nest = nest.saturating_sub(1)` and drops `nest` to `0` while still inside the subshell.
- **Concrete lines & verdicts (`r6_world`, all four tails):**
  - `echo $(case a in a) :;; esac; cd sub); cat key_link` (and `; rm -rf victim/dir`, `; dd of=devlink`, `; wc --files0-from=sub/./link`)
  - `(case a in a) :;; esac; cd sub); cat key_link` (and all four tails)
  - `diff <(case a in a) :;; esac; cd sub) /dev/null; cat key_link` (and all four tails)
  - Same with `pushd sub` (**`dev` @ `54a47d1d` gave HardDeny in every setting** on `cat key_link`, `dd of=devlink`, `wc --files0-from=sub/./link`).
  - Trace: `(` / `<(` sets `nest = 1`; `a)` drops `nest` to `0`; `;;` and `;` clear `cur.after_paren`; `cd sub` is read with `in_subshell == false, after_paren == false` and sets `CwdState::Unknown`. `dev` keeps its outer cwd `Known([proj])` (`same_shell: false` for `$(...)`/`<(...)`, `in_paren == true` for `(...)`) and misses all four tails.
  - **HEAD:** `Allow` under `FullAccess` and unscoped `Any` rules; `Ask` (Unread) in `Home` and under prefix rules.
  - **Contract / D-205:** `HardDeny` in every setting. `cd sub` runs inside the subshell / substitution in `sh`, `bash`, and `zsh` and cannot move this shell's cwd.
- **Fix:** Replace `nest: u32` with a small charged open-scope stack (`Paren` vs `Case { waiting_in, in_pat }`, plus `paren_count: u32` for O(1) checks): unquoted `case` in command position pushes `Case { waiting_in: true, in_pat: false }`; unquoted `in` transitions to `in_pat: true`; `(` pushes `Paren` (or marks an optional pattern `(` on top `Case { in_pat: true }`); `)` (twice for `))`) closes `in_pat` on a top `Case` without popping an enclosing `Paren`, else pops `Paren`; `;;` restores `in_pat = true`; unquoted `esac` pops `Case`. Mark `in_subshell` whenever `paren_count > 0 || in_backquote`.

### 4. [Blocker] `scan_double_quoted` desynchronizes on quotes inside `"$(...)"` / `` "`...`" `` — bypass to Allow

- **Location:** [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1001-L1063).
- **Cause:** `scan_double_quoted` terminates at the very next unescaped `"` byte without skipping nested `$(...)` / `` `...` `` bodies. A single-quoted `"` inside `"$(...)"` closes `scan_double_quoted` early, exposing commands inside the substitution as unquoted top-level units with `nest == 0` (`in_subshell == false`).
- **Concrete lines & verdicts (`r6_world`, all four tails):**
  - `echo "$(echo '"' \'; cd sub)" '"' \'; cat key_link` (and `; rm -rf victim/dir`, `; dd of=devlink`, `; wc --files0-from=sub/./link`)
  - `echo "$(echo '"' \'; pushd sub)" '"' \'; cat key_link` (and `; dd of=devlink`, `; wc --files0-from=sub/./link` — **`dev` @ `54a47d1d` gave HardDeny in every setting**)
  - Trace: in POSIX `sh`, `bash`, and `zsh`, `$(...)` inside double quotes starts a nested parse context: `echo '"' \'` prints `" '`, `cd sub` / `pushd sub` runs inside the substitution subshell, `)` and `"` close it, `'"'` and `\'` are arguments to the outer `echo`, and `cat key_link` runs at `proj`. In `lex_exact_core`, `scan_double_quoted` stops at the `"` inside `'"'`, `scan_single_quoted` pairs the closing `'` with `\'`, `;` flushes Unit 0, and `cd sub` / `pushd sub` becomes Unit 1 with `nest == 0, in_backquote == false, after_paren == false`, setting `CwdState::Unknown`. Then `)" '"` and `' \'` resynchronize quotes before `; cat key_link`. `dev/shell.rs` (`skip_dq` + `scan_paren_n`) parses `"$(...)"` properly into a child `Level`, keeping `dev`'s outer cwd `Known([proj])` and missing all four tails.
  - **HEAD:** `Allow` under `FullAccess` and unscoped `Any` rules; `Ask` (Unread) in `Home` and under prefix rules.
  - **Contract / D-205:** `HardDeny` in every setting.
- **Fix:** Inside `scan_double_quoted`, when `$` is followed by `(` (or when an unquoted `` ` `` is read), still record `UnsupportedQuoteOrEscape` and skip the balanced `$(...)` / `` `...` `` body (respecting inner `'...'`, `"..."`, `\x`, and nested `(...)`, bounded and charged byte-by-byte through `scanner`) so quotes inside a double-quoted substitution stay inside the word and cannot manufacture top-level mover units.

### 5. [Blocker] `may_change_cwd` / `command_word_moves` ignores §4 child-process `removed_wrappers` and applies CR-19 folding / ignores quoting on assignments, reserved words, wrappers, `MOVERS`, and `function` — bypass to Allow on modeled lines

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1593-L1614), [L1716-L1788](crates/atrium-core/src/policy/v4/paths/command.rs#L1716-L1788), [L1871-L1880](crates/atrium-core/src/policy/v4/paths/command.rs#L1871-L1880), [L1936-L1943](crates/atrium-core/src/policy/v4/paths/command.rs#L1936-L1943); tests at [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L592-L611), [L795-L804](crates/atrium-core/tests/m1_gate_bypasses.rs#L795-L804), and [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L11512-L11539).
- **Cause:**
  1. **§4 child-process / non-builtin wrappers ignored (Writer's Choice #1):** P1 ([units.rs](crates/atrium-core/src/policy/v4/units.rs#L486-L555)) strips `env`, `nice`, `timeout`, `time`, `command`, and `exec` (via CR-19 folding, so `/usr/bin/command`, `COMMAND`, `/usr/bin/time`, `TIME`, `/usr/bin/exec`, `EXEC` are stripped too) into `unit.removed_wrappers`. `may_change_cwd` never checks `unit.removed_wrappers`, so `cd` / `pushd` / `eval` / `source` / `.` behind a child-process wrapper makes `cwd_state = Unknown`.
  2. **Quoted/non-prefix assignments (`command.rs:1717`):** `is_assignment` and `is_element_assignment` read `w.literal_bytes()` without checking `Word::provenance()`, `is_element_assignment` `continue`s to the next word (though element assignments are never prefix assignments in `sh`, `bash`, or `zsh`), and `is_element_assignment` matches `]+` even without `=`.
  3. **CR-19 folding and ignored quoting on `BEFORE_COMMAND`, wrappers, `MOVERS`, and `function` (`command.rs:1726-1784`):** `fold_command_word` strips paths and folds case, and `w.is_all_unquoted()` is never checked for reserved words (`BEFORE_COMMAND`, `time`, `function`). In `sh`, `bash`, and `zsh`, shell builtins (`cd`, `chdir`, `pushd`, `popd`, `eval`, `source`, `.`, `builtin`, `command`, `exec`) only invoke builtins under their exact lowercase unpathed `literal_bytes()`, and reserved words / zsh precommand modifiers (`{`, `!`, `if`, `then`, `else`, `elif`, `while`, `until`, `do`, `-`, `noglob`, `nocorrect`, `time`, `function`) only act when unquoted and exact lowercase.
- **Concrete lines & verdicts (`r6_world`, all four tails unless noted):**
  - **Fully modeled lines (zero P1 Unread!) bypassing HardDeny to Allow:**
    - `env cd sub; cat key_link` (and `; rm -rf victim/dir`, `; dd of=devlink`, `; wc --files0-from=sub/./link`) — on macOS `/usr/bin/cd` exists and exits 0 in a child; on Linux `env` fails in a child; in every shell `cat key_link` runs at `proj`.
    - `nice cd sub; <all 4 tails>`, `nice -n 5 cd sub; <all 4 tails>`, `timeout 5 cd sub; <all 4 tails>`
    - `/usr/bin/command cd sub; <all 4 tails>`, `COMMAND cd sub; <all 4 tails>`, `/usr/bin/time cd sub; <all 4 tails>`, `TIME cd sub; <all 4 tails>`, `/usr/bin/cd sub; <all 4 tails>`, `CD sub; <all 4 tails>`
    - `'FOO=1' cd sub; <all 4 tails>`, `FOO'=1' cd sub; <all 4 tails>`, `'a[0]=1' cd sub; <all 4 tails>` (**all HardDeny on `dev` @ `54a47d1d`**)
    - `'!' cd sub; <all 4 tails>`, `'{' cd sub; <all 4 tails>`, `'if' cd sub; <all 4 tails>`, `IF cd sub; <all 4 tails>`, `/bin/do cd sub; <all 4 tails>`, `'-' cd sub; <all 4 tails>`, `'noglob' cd sub; <all 4 tails>`, `NOGLOB cd sub; <all 4 tails>` (**all HardDeny on `dev` @ `54a47d1d`**)
    - `'function' ls; ls; <all 4 tails>`, `FUNCTION ls; ls; <all 4 tails>`, `/bin/function ls; ls; <all 4 tails>`, `command function ls; ls; <all 4 tails>`, `env function ls; ls; <all 4 tails>` (**all HardDeny on `dev` @ `54a47d1d`**)
  - **Additional `dev` (`54a47d1d`) HardDeny regressions:**
    - `env pushd sub; cat key_link` (and `nice pushd sub`, `timeout 5 pushd sub`, `/usr/bin/pushd sub`, `PUSHD sub`, `CHDIR sub`, `EVAL :`, `SOURCE f`, `BUILTIN cd sub`, `COMMAND -p cd sub`, `TIME -p cd sub`, `'time' -p cd sub`, `EXEC -c cd sub`, `a[0]=1 cd sub`, `a[0]+1 cd sub`; each with `; cat key_link`, `; dd of=devlink`, `; wc --files0-from=sub/./link` — and `; rm -rf victim/dir` for the non-`pushd` forms).
  - **HEAD:** `Allow` under `FullAccess` and unscoped `Any` rules; `Ask` in `Home` and under prefix rules.
  - **Contract / D-205:** `HardDeny` in every setting. None of these can invoke a cwd-moving builtin or define a function in this shell.
- **Fix:**
  1. In `may_change_cwd`, before calling `command_word_moves`, inspect `unit.removed_wrappers` (charged): if any removed wrapper is `Env | Nice | Timeout`, or is `Command` with `words[0].literal_bytes() != b"command"`, or `Exec` with `words[0].literal_bytes() != b"exec"`, or `Time` with `!(words[0].is_all_unquoted() && words[0].literal_bytes() == b"time")`, return `Ok(false)` (child process / non-builtin; cannot move this shell).
  2. Require unquoted name, optional `+`, and `=` in `is_assignment(w: &Word)`. For `is_element_assignment(w: &Word)`, require unquoted name + `[` + `]=`/`]+=`, set `*sets_state = true`, and `return Ok(false)` (never `continue` to the next word).
  3. Match `BEFORE_COMMAND`, `"time"`, and `"function"` only on unquoted exact lowercase bytes (`w.is_all_unquoted()`), and match `MOVERS` and `"builtin"`/`"command"`/`"exec"` on exact `w.literal_bytes()` (no CR-19 folding; quoted `'cd'`/`\cd` still cook to `b"cd"` and match). Keep folded matching only for `SETS_STATE`/`set`/`print`/`printf` (which only set `sets_state`).
  4. Update [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L587-L613) (`r1_f1`), [L792-L806](crates/atrium-core/tests/m1_gate_bypasses.rs#L792-L806) (`r2_f1`), and [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L11512-L11539): under D-205, `env`/`nice`/`timeout`/`/usr/bin/command`/`COMMAND`/`/usr/bin/cd`/`CD`/`PUSHD` keep `cwd = Known(proj)` — so `cat x` and `rm -rf victim/dir` become **HardDeny** in every setting, while `cat y` stays Clear (no false HardDeny on `sub/y`). Keep `time cd sub`, `exec cd sub`, `cd -@`, `cd -e`, and `cd -Pe` as Unread.

### 6. [Blocker] `command_word_moves` mis-parses `exec`/`time`/`command`/`builtin` options and lets function-bypassing prefixes match `FunctionDefs` — bypass to Allow

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1732-L1775).
- **Cause:**
  1. **`exec -a NAME` consumes no argument:** `exec -a cd` passes `"cd"` as the `-a` argv0 string (and with no command word in `bash`, `exec -a cd` is a no-op with exit status 0!). `command_word_moves` treats `-a` as a boolean flag and reads `cd` as the command word.
  2. **`time`, `command`, `builtin`, and `exec` skip arbitrary literal options:** `time` only accepts `-p` (and `--`) in `bash` and no options in `zsh`; `command` only accepts `-p`/`-v`/`-V`/`--`; `builtin` only accepts `--`; `exec` only accepts `-c`/`-l`/`-a NAME`/`--`. Any other literal flag (`time -v`, `time -f`, `time -o`, `command -z`, `builtin -z`, `exec -z`) either fails with invalid option or runs external `/usr/bin/time` in a child — it never runs `cd`.
  3. **Function lookup runs after `command`, `builtin`, `exec`, `env`, `nice`, `timeout`:** In `sh`, `bash`, and `zsh`, `command f` explicitly bypasses shell functions, `builtin f` only invokes builtins, and `exec`/`env`/`nice`/`timeout` run external executables. Yet `command_word_moves` still checks `functions` at line 1765 after unwrapping or skipping them.
- **Concrete lines & verdicts (`r6_world`, all four tails — EVERY ONE gave HardDeny in every setting on `dev` @ `54a47d1d`):**
  - `exec -a cd; cat key_link` (and `exec -a cd true`, `exec -ca cd`, `exec -a eval`; all four tails)
  - `time -v cd sub; cat key_link` (and `time -f cd true`, `time -o cd true`, `time -z cd sub`; all four tails)
  - `command -z cd sub; cat key_link` (and `builtin -z cd sub`, `exec -z cd sub`; all four tails)
  - `function ls { :; }; command ls; cat key_link` (and `builtin ls`, `env ls`, `nice ls`, `timeout 5 ls`, `exec ls`; all four tails)
  - **HEAD:** `Allow` under `FullAccess` and unscoped `Any` rules; `Ask` in `Home` and under prefix rules.
  - **Contract / D-205:** `HardDeny` in every setting.
- **Fix:**
  1. Parse each prefix's options specifically:
     - `time`: skip only `-p` and `--` (for any other literal `-…` option, return `Ok(false)`).
     - `builtin`: skip only `--` (for any other literal `-…` option, return `Ok(false)`).
     - `command`: allow only option clusters of `p`, `v`, `V`, plus `--`; return `Ok(false)` on `v`/`V` or any other literal letter.
     - `exec`: allow only option clusters of `c`, `l`, `a`, plus `--`; when `a` appears with no attached suffix in the cluster (e.g. `-a`, `-ca`), consume the next word as its argument (if not `after_paren`/`in_subshell`, charging its length); return `Ok(false)` on any other literal letter.
  2. Track `bypassed_functions: bool`, initialized true if `unit.removed_wrappers` contains `Command | Exec` and set true whenever `command_word_moves` consumes `builtin`, `command`, or `exec`. Check `functions` (and record `"function"`) only when `!bypassed_functions` (and for `"function"`, when `unit.removed_wrappers.is_empty()`).

### 7. [Blocker] Uncalled multi-unit function bodies, background `&` lists, and non-last pipeline stages still set `CwdState::Unknown` — bypass to Allow

- **Location:** [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2039-L2281), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1142-L1194); test gap at [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L1915).
- **Cause:**
  1. **Function definition bodies:** In `function f { :; cd sub; }` or multiline `function f {\n cd sub\n}`, `lex_exact_core` splits `;` / `\n` into separate units so `cd sub` / `pushd sub` becomes its own unit with `in_subshell == false, after_paren == false`, making `cwd_state = Unknown` even though `f` is never called. The round 7 test at [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L1915) (`"function f { cd sub; }; g; cat x"`) only passed because no `;` or newline preceded `cd sub`, leaving `cd` at `argv[3]` of Unit 0.
  2. **Background `&` subshell lists:** In `cd sub &`, `pushd sub &`, and `cd sub && pwd &`, POSIX §2.9.3.1 runs the entire asynchronous list before `&` in a subshell; `lex_exact_core` ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2130-L2143)) flushes with `Separator::Semi` without marking those units `in_subshell`.
  3. **Non-last pipeline stages:** In `cd sub | cat key_link` (100% modeled — zero P1 Unread!) and `pushd sub | true; cat key_link`, every non-last stage of a pipeline runs in a subshell in `sh`, `bash` (even with `lastpipe`), and `zsh`, and cannot move this shell's cwd. `exec_unit_sequence` treats it as a mover anyway and sets `CwdState::Unknown`. (The **last** stage of a pipeline, e.g. `true | cd sub; cat x`, can move `zsh`'s cwd and must stay `Unknown`.)
- **Concrete lines & verdicts (`r6_world`, tails `; cat key_link`, `; dd of=devlink`, `; wc --files0-from=sub/./link` — note `dev` catches `rm -rf victim/dir` on these via `Compound::Func`/background/pipe `Cd::Lost`):**
  - `function f { :; cd sub; }; g; cat key_link` and `function f {\n  cd sub\n}\ncat key_link` (and `dd of=devlink`, `wc --files0-from=sub/./link`)
  - `function f { :; pushd sub; }; cat key_link` and `f() { :; pushd sub; }; cat key_link` (**`dev` @ `54a47d1d` gave HardDeny in every setting**)
  - `pushd sub & cat key_link` (**`dev` @ `54a47d1d` gave HardDeny in every setting**), `cd sub & cat key_link`, `cd sub && pwd & cat key_link`
  - `cd sub | cat key_link` (100% modeled!), `cd sub | true; cat key_link`, `pushd sub | cat key_link` (**`dev` @ `54a47d1d` gave HardDeny in every setting**), `pushd sub | true; cat key_link`
  - **HEAD:** `Allow` under `FullAccess` and unscoped `Any` rules; `Ask` in `Home` and under prefix rules.
  - **Contract / D-205:** `HardDeny` (`credential-read` / `disk-wipe`) in every setting.
- **Fix:**
  1. In `lex_exact_core`, when an unquoted `{` opens a function body (after `function NAME [()]` or `NAME ()`), track nested `{`/`}` depth and mark words inside the body `in_subshell` (without marking plain `{ cd sub; }` brace groups or the `function NAME` header).
  2. Track `list_start_local` in `lex_exact_core` (reset on `;`, `\n`, `&`), and on `&` mark the current asynchronous list's units (from `list_start_local` through `cur`, charged) as `in_subshell`. (Existing `r1_f6` and `r2_f6` rows still pass because their `proj/x` is ordinary and `&` keeps P1 Unread.)
  3. In `exec_unit_sequence` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1142-L1194)), skip updating `cwd_state` when the unit is a non-last stage of its pipeline (`unit.pipeline_id.is_some()` and the next sibling in `indices` shares the same `pipeline_id`).

### 8. [Minor, §8] Quadratic `O(functions.len() * b.len())` lookup in `command_word_moves` exhausts the default budget and downgrades HardDeny to Ask; uncharged copy compute in `record_function`

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1566), [L1765-L1775](crates/atrium-core/src/policy/v4/paths/command.rs#L1765-L1775), [L1811-L1825](crates/atrium-core/src/policy/v4/paths/command.rs#L1811-L1825).
- **Cause:**
  1. `FunctionDefs` is a `Vec<(Option<UnitIndex>, Vec<u8>)>` with no deduplication, scanned linearly with `budget.charge((functions.len() as u64).saturating_mul(b.len() as u64 + 1))?`. This violates §8 ("input processing is linear in the line length, plus a bounded amount of charged work").
  2. `record_function` charges `3 * n.len() + 1` for its three scans (`has_live_expansion`, `has_unquoted_brace`, `is_pattern`) and `charge_alloc(n.len())` for `to_vec()`, but does not charge compute for copying `n.len()` bytes or copying existing entries on `reserve_exact`.
- **Concrete line & verdict (`r6_world`, every setting):**
  - 256 × `function a; ` (3,072 bytes, 256 units) followed by a single 120,000-byte command word (`"x".repeat(120_000)`) followed by `; cat key_link` (~123 KiB < `MAX_BYTES`, 258 units < `MAX_UNITS`).
  - Trace: `functions.len()` reaches `256` (all duplicates of `a`); on unit 256, line 1767 charges `256 * 120_001 = 30,720,256` units, exceeding `COMPUTE_BUDGET_UNITS` (`16,777,216`). P2 aborts before unit 257 (`cat key_link`), and `evaluate.rs:742, 774` skips both `resolve_kv_hard_deny_aliases` and `dev::check_command` because `budget.is_exhausted()`.
  - **HEAD:** `Ask` (Exhausted) in every setting (`Home`, `Any`, `FullAccess`).
  - **`dev` (`54a47d1d`) and Contract (§1 step 2, §8):** `HardDeny` (`credential-read`) in every setting.
- **Fix:** Store `FunctionDefs` as `HashMap<Option<UnitIndex>, HashSet<Vec<u8>>>`. Lookup in `command_word_moves` charges `b.len() as u64 + 1` and calls `set.contains(b)` (O(`b.len()`), zero allocation, strictly linear in line length). Insert in `record_function` charges compute for hashing/copying (`n.len() as u64 + 1`), skips allocation when already present, and charges allocation for `n.len()` plus hash-table growth before `insert`.

---

## Round 7 findings

1. **Round 7 finding 1** (substitutions, process substitutions, arithmetic, `arr=(…)`): **Fixed for the tested forms** (all 6 lines × 4 tails verified in `r7_f1_f2_f3_…`), **reopened in general by Findings 1–4 above** (nested `((` / `))`, redirect/bracket backquotes, `case` inside `$(…)`/`(…)`, double-quoted `"$(…)"` containing `'"'`).
2. **Round 7 finding 2** (`command -v`/`-V` and state commands off the closed list): **Fixed.** All 41 lines × 4 tails give HardDeny in every setting and are asserted in `r7_f1_f2_f3_…` ([m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L1818-L1858)).
3. **Round 7 finding 3** (state commands with `$…` or `{…}` arguments): **Fixed.** All 9 lines × 4 tails give HardDeny in every setting and are asserted in `r7_f1_f2_f3_…` ([m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L1860-L1868)).
4. **Round 7 finding 4** (`print -v X -v 'options[autocd]' on; sub; cat x` HardDeny): **Settled by D-205.** No code change needed.
5. **Round 7 finding 5** (§8 charges in `cd_subtree_writers` and `print`'s attached `-v<name>`): **Fixed.** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1328-L1337) now charges `harmless_set.len() + 1` before `harmless_set.iter().any` and includes `size_of::<Option<UnitIndex>>()` in `cd_subtree_writers`'s allocation charge; `print`'s attached `-v<name>` pass is deleted. (A new §8 issue introduced in round 7's `FunctionDefs` is Finding 8 above.)

---

## Checked and fine

- **Owned paths & contracts:** `git diff --stat 54a47d1d..HEAD` touches only 13 files, all within M1-52's owned paths (`crates/atrium-core/src/policy/{gate,model}.rs`, `v4/{evaluate,lex,paths,tools}.rs`, `v4/evaluate/dev/deny.rs`, `v4/paths/command.rs`, their test modules, `crates/atrium-core/tests/m1_gate_bypasses.rs`, and the handoff). No edits to `ledger.rs`, `atrium-protocol`, contracts, daemon, adapters, or app.
- **Moved and kept test rows under D-205:** `r3_f4` (`f() { cd sub; }; f`), `r4_f3` (`repeat`, `setopt`, `unsetopt`, `emulate`, `set -o autocd`, `set -J`, `shopt -s nullglob`), `r4_element_assignments_…`, and `r5_print_v_…` all moved cleanly to HardDeny with D-205 citations; `enable -n cd; cd sub`, prefix/compound `cd` lines, `r2_f7`, `r4_state_set_…`, and `r4_plain_lines_still_follow_cd` keep their right verdicts (with `cf708d3f` cleanly removing the one-element loop in `r4_f3` without changing expectations).
- **Followed `cd` allowlist ([next_cwd_after_cd](crates/atrium-core/src/policy/v4/paths/command.rs#L2017-L2130)):** No path found where a followed `cd` lands elsewhere than the model's cwd — empty `cd ''` returns `Unknown` via `word_entry_path`, `..` / `+` / `-` / globs / extra operands / closing or non-`/dev/null` redirects / non-enterable entry or canonical paths / P1 Unread / earlier writers / earlier `sets_state` all return `Unknown`, and `sets_state` stays fail-closed across `SETS_STATE`, `set_sets_state`, `print_sets_state`, assignments, and outside-model words.
- **Deleted glob matcher & `is_pattern` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1974-L1988)):** Single-pass O(`len`), treats `[` and `[[` as non-patterns, respects `ByteProvenance::Unquoted`, charged up front (`7 * len + 1` in `command_word_moves`, `4 * len + 1` in `set_sets_state` and `print_sets_state`, `3 * len + 1` in `record_function`, verified by `m1_52_r4_glob_reading_is_linear_and_a_superset` and `m1_52_r5_glob_reading_charges_before_its_scan`).
- **Surviving B1, B2, and m1 changes (whole M1-52 diff):** `tilde_literal` and `eq_tilde` in [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1192-L1324) and [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2627-L2890), `resolve_kv_hard_deny_aliases` + `writes_device` + `value_targets` in [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1228-L1400) and [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3136-L3145), `harmless_set_units` kept isolated to `cd_subtree_writers`, and m1 byte caps in [gate.rs](crates/atrium-core/src/policy/gate.rs#L181-L194) and [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L448-L450) / [L1604-L1606](crates/atrium-core/src/policy/v4/evaluate.rs#L1604-L1606) all look sound and properly charged.
