Saved by the orchestrator from `.orchestration/logs/M1-52-review24-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`, 1244 s), on `agent/opus/M1-52-gate-policy-bypasses` @ `526b12d` (round 24, D-218). Orchestrator verification on a merge with `dev` (`ea1b0c1`): all green, 1392 passed, 0 failed.

# M1-52 review, round 24 (Neon)

## Verdict

**request changes**

Round 24 cleanly wires the D-218 Allow→Ask override (with HardDeny, Deny rules, and TooLarge preserved, and `remember_matcher` cleared), fixes round 23 findings 2 and 4 without regressions or new false HardDenies on calls read in full, closes round 23 findings 1–4's concrete lines (`r24_f1`–`r24_f4`), and changes only Allow→Ask expectations on directory-changing lines citing D-218. However, auditing the new D-218 scanners (`unit_changes_dir`, `changes_dir`/`argv_changes_dir`, `raw_changes_dir`) finds 3 Blockers and 1 Major where directory changes that P1 and/or `dev`'s lexer already see still reach **Allow** under **Home + Any** and **FullAccess** (and for `repeat`, under Home prefix/exact rules too), plus 1 Minor for §8 under-charging in `changes_dir` and `real_cwds`.

## Findings

### 1. Blocker — Reserved-word and compound prefixes (`time -p`, `function … {`, `coproc NAME {`, `repeat N`, zsh `always`) bypass D-218 in both `unit_changes_dir` and `argv_changes_dir`

- **Where:**
  - [command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L1858-L1871) (`BEFORE_COMMAND`) and [command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L2013-L2016) (`unit_changes_dir`)
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1501-L1561) (`{`, `function`, `coproc`, `}` do not flush `cur`), [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3371-L3373) (`changes_dir` reads only `u.seg.argv`), and [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3427-L3428) (`argv_changes_dir`)
- **Cause:**
  Both `unit_changes_dir` and `argv_changes_dir` peel a fixed single-word prefix list before checking `CD_FAMILY` / `env`, missing shell prefixes that both lexers keep in the same unit's `argv`:
  1. **`time -p`:** POSIX and bash `time` is a reserved word accepting `-p` (`time -p cd sub` runs the builtin `cd` in the current shell). P1 leaves `time -p` unstripped (`UnsupportedWrapperForm`), `dev` unwraps it into `u.eff = ["cd", "sub"]` via `wrapper_opts("time")` but `changes_dir` ignores `u.eff`, and both `unit_changes_dir` and `argv_changes_dir` advance only one word on `"time"` and then stop at `"-p"`.
  2. **`function [NAME…] {`:** bash and zsh function syntax without `()` (`function f { cd sub; }; f`, zsh anonymous `function { cd sub; }`). Neither P1 nor `dev` splits on `{`, so the unit's `argv` is `["function", "f", "{", "cd", "sub"]` (or `["function", "{", "cd", "sub"]`), and neither scanner skips `function` + name(s).
  3. **`coproc NAME {`:** bash named coprocess (`coproc NAME { cd sub; }`). `argv` is `["coproc", "NAME", "{", "cd", "sub"]`; `argv_changes_dir` skips `"coproc"` and stops at `"NAME"`, while `unit_changes_dir` does not list `"coproc"`.
  4. **zsh `repeat N` and `{ …; } always { …; }`:** `repeat 1 cd sub` has `argv = ["repeat", "1", "cd", "sub"]` (and `repeat` is not in [tools.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/tools.rs#L2101-L2120)'s `outside_reserved`, so P1 treats it as Clear/unknown); `{ true; } always { cd sub; }` produces unit 1 `["}", "always", "{", "cd", "sub"]`, stopping at `"}"`.
- **Concrete lines, settings, and verdicts:**
  - World: `r24_world()` (`proj/sub` exists, ordinary):
    - `time -p cd sub` (and `time -p pushd sub`, `time -p popd`, `time -p chdir sub`, `time -p { cd sub; }`, `time -p cd sub && ls`)
    - `function f { cd sub; }; f` (and `function f { pushd sub; }; f`, `function { cd sub; }`)
    - `coproc MYP { cd sub; }`
    - `repeat 1 cd sub`
    - `{ true; } always { cd sub; }`
  - Current verdicts: Ask (Unread) in Home and under prefix rules, **Allow** under **Home + Any** (unscoped) and **FullAccess**; `repeat 1 cd sub` is also **Allow** under Home + `["repeat"]` prefix / exact rule and is rememberable in Home.
  - D-218 requires: non-rememberable **Ask** in every setting.
- **Fix:**
  In both `unit_changes_dir` ([command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L2013-L2016)) and `argv_changes_dir` ([shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3427-L3428)):
  - For `"time"` (when unquoted / reserved-word spelling): skip trailing `-p` / `--` options before continuing.
  - For `"function"`: advance past optional function name words up to `{` (or `(`), then continue into the body (same for `"coproc"` when followed by `NAME {`, and `"repeat"` followed by count `N`, and `"}"` followed by `"always"`).

### 2. Blocker — `shell::changes_dir` ignores command-word substitutions that both lexers already resolve to `cd`/`chdir`/`pushd`/`popd` (`$(command -v cd) sub`)

- **Where:**
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1642-L1659), [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1765-L1785), and [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3607-L3620) (`substituted_program_at` resolves `$(command -v cd)` / `` `command -v cd` `` / `$(whence cd)` into a `Unit` with `eff = ["cd", "sub"]`)
  - [best_effort.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1710-L1735) (`substituted_program_budgeted` puts `["cd", "sub"]` into `alt_argv`)
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3371-L3373) (`changes_dir` inspects only `u.seg.argv`, never `u.eff` / `u.alt` or `substituted_program`)
- **Cause:**
  In `sh`, `bash`, `dash`, and `zsh`, `command -v cd` prints `cd` (and zsh `whence cd` prints `cd`), so `$(command -v cd) sub` runs `cd sub` in the current shell. Both `dev/shell.rs` and P1's `lex/best_effort.rs` already recognize this and produce a unit reading with `eff = ["cd", "sub"]` (and unwrap `$(command -v command) cd sub` / `$(command -v builtin) cd sub` to `eff = ["cd", "sub"]`). However, `output_texts` ([shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4145-L4152)) emits nothing for `command -v` / `whence`, the inner `command -v cd` unit returns `false` as a query ([shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3443)), and `changes_dir` reads only `u.seg.argv` (`["$(command -v cd)", "sub"]`), discarding the resolved command word.
- **Concrete lines, settings, and verdicts:**
  - World: `r24_world()`:
    - `$(command -v cd) sub`
    - `` `command -v cd` sub ``
    - `$(command -v pushd) sub`
    - `$(command -v popd)`
    - `$(command -v chdir) sub`
    - `$(whence cd) sub`
    - `$(command -v command) cd sub`
    - `$(command -v builtin) cd sub`
  - Current verdicts: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
  - D-218 requires: non-rememberable **Ask** in every setting.
- **Fix:**
  In `argv_changes_dir` ([shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3421-L3425)), when the command word `w` at position `i` satisfies `has_command_substitution(w, m)`, resolve `substituted_program(w, m)` (charged) and match on the resolved name (looping if it resolves to `builtin`, `command`, `exec`, or `time`). This keeps `env cd sub`, `nice cd sub`, and `timeout 5 cd sub` unaffected while catching every substituted command word `dev` already resolves.

### 3. Blocker — `env -C` / `--chdir` (and `exec -a` with attached arg) bypass D-218 via four cooperating gaps in `unit_changes_dir`, `argv_changes_dir`, `env_payloads_bounded`, and `raw_changes_dir`

- **Where:**
  - [command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L1992-L1999) (`unit_changes_dir` rejects `WrapperKind::Nice | Timeout | Env` and non-literal `Command`/`Exec`/`Time` before checking `env -C`), [command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L2034) (`exec` `ob.ends_with(b"a")`), and [command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L2040-L2057) (`env` loop breaks on any non-`-` word)
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3380-L3399) (`raw_changes_dir` splits on `\`/`'`/`"` and checks `--ch` rather than `--c`), [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3447) (`exec` `o.ends_with('a')`), [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3452-L3470) (`env` loop breaks on any non-`-` word, and `argv_changes_dir` stops at `nice`/`timeout`/`env env`), and [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4759) (`env_payloads_bounded` searches only the first `base(w) == "env"`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1261-L1271) and [mod.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L371-L375) (`walk.overflow` wipes `a.units` empty and routes to `raw_changes_dir`, while `lex/best_effort.rs` emits no synthetic `cd` unit for `env -C`)
- **Cause:**
  1. Both `unit_changes_dir` and `argv_changes_dir` break out of their `env` option loops at the first word not starting with `-`, so any value-taking `env` option before `-C`/`--chdir` (`-u NAME`, `--unset NAME`, `-a NAME`, `--argv0 NAME`, `-P PATH`, `-S STR`, `--split-string STR`) hides `-C`/`--chdir`. For `-S '--chdir sub ls'`, `strip_prefix("--")` leaves `"chdir sub ls"`, failing `"chdir".starts_with(...)`.
  2. `unit_changes_dir` immediately returns `Ok(false)` when `removed_wrappers` contains `Nice`, `Timeout`, `Env`, or non-literal `Command`/`Exec`/`Time` — copying D-205's child-wrapper check for `cd`, even though `env -C` always changes a child's directory and still runs under `nice env -C`, `timeout 5 env -C`, or `env env -C`. `argv_changes_dir` likewise stops at `nice`/`timeout`/`env env`.
  3. Normally `dev`'s `env_payloads_bounded` masks (1) and (2) by generating `cd D && …`, but fails in two independent ways:
     - `argv.iter().position(|w| base(w, m) == "env")` ([shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4759)) stops at an *earlier* word whose basename is `env` (e.g. `BAR+=/env` behind `FOO+=1`, or `function env { … }`), where `unwrap_steps` also stops before reaching the real `env`.
     - Any non-structural `walk.overflow` on the line (such as `echo {1..1000}; …`, which `adversarial_ordinary` confirms is Allow, not TooLarge) clears `a.units` in `analyze_line_kept`, routing to `raw_changes_dir`. `raw_changes_dir` splits on `\`/`'`/`"` (so `-\C`, `e\nv`, `--c\hdir` break into fragments) and requires `--ch` (missing GNU `env`'s unambiguous `--c` prefix accepted by `env_long`, `argv_changes_dir`, and `unit_changes_dir`).
  4. In `unit_changes_dir` and `argv_changes_dir`, `exec` checks `ends_with('a')` to consume `-a NAME`; an attached argument ending in `a` (`exec -aa env …` / `exec -aa cd sub`, valid in bash `getopt("cla:")`) also ends with `'a'`, causing `i += 1` to skip the command word itself.
- **Concrete lines, settings, and verdicts:**
  - World: `r24_world()`:
    - Without brace overflow (bash/zsh):
      - `FOO+=1 BAR+=/env env -u X -C sub ls`
      - `FOO+=1 BAR+=/env env --unset X --chdir sub ls`
      - `function env { env -C sub ls; }; env`
      - `exec -aa cd sub` (bypasses `exec cd` under D-218's definition)
    - With `echo {1..1000}; …` (`walk.overflow` → `raw_changes_dir` fallback; sh/bash/dash/zsh):
      - `echo {1..1000}; nice env -\C sub ls`
      - `echo {1..1000}; timeout 5 env -\C sub ls`
      - `echo {1..1000}; env env -\C sub ls`
      - `echo {1..1000}; env -u X -\C sub ls`
      - `echo {1..1000}; e\nv -u X -C sub ls`
      - `echo {1..1000}; env -u X --c sub ls` (GNU `env`)
      - `echo {1..1000}; e\nv -S '--chdir sub ls'` (GNU `env`)
      - `echo {1..1000}; exec -aa env -\C sub ls` (bash)
  - Current verdicts: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
  - D-218 requires: non-rememberable **Ask** in every setting.
- **Fix:**
  - In `unit_changes_dir` and `argv_changes_dir`:
    - When a child wrapper (`nice`, `timeout`, `env`, or non-literal `command`/`exec`/`time`) is present, suppress only `CD_FAMILY`, **not** `env -C`/`--chdir` (check `env` options inside `unit.argv` even when `removed_wrappers` has a child wrapper, and in `argv_changes_dir` skip known child wrappers like `nice`/`timeout`/`env` while tracking `in_child = true` so `cd` returns `false` but `env -C` returns `true`).
    - In the `env` option loop, advance past separate arguments of `-u`/`-a`/`-P`/`-S`/`--unset`/`--argv0`/`--split-string` (and for `-S`/`--split-string`, check its string for `-C`/`--c…`/`cd`/`chdir`/`pushd`/`popd` or reuse `split_words`), or scan all `env` option words before the command using `scan_env`.
    - For `exec`, consume the next word only when `'a'` is the *first* `'a'` in the short-option cluster and sits at the end (`ob[1..].iter().position(|&c| c == b'a') == Some(ob.len() - 2)`), not when an earlier `'a'` already consumed the rest of the word as `NAME`.
  - In `dev/shell.rs`:
    - In `env_payloads_bounded`, iterate over every `k` where `base(&argv[k], m) == "env"` (or let `unwrap_steps` advance past `NAME+=value` assignments) instead of stopping at the first `position`.
    - In `raw_changes_dir`, strip `'`/`"`/`\` before tokenizing (charged) and accept `--c` as a prefix of `--chdir` (i.e. `t == "--c"` or `t.starts_with("--c=")` / `t.starts_with("--ch")`).

### 4. Major — `argv_changes_dir` rejects `NAME+=value` assignments after reserved words inside `eval`, substitutions, and unmodeled `-c` scripts

- **Where:**
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3360-L3362) (`is_assignment_word`) and [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3414-L3417) (`argv_changes_dir`)
  - [best_effort.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/lex/best_effort.rs#L920) (`assignment_candidate = pending.is_none() && cur.raw_argv.is_empty()`)
- **Cause:**
  P1's `unit_changes_dir` calls `is_assignment` ([command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L2405-L2412)), which strips a trailing `+` before `=` so `FOO+=1 cd sub` is skipped. In `dev/shell.rs`, however, `argv_changes_dir` calls `is_assignment_word(w)` (`w.split_once('=').is_some_and(|(n, _)| is_name(n))`), which rejects `FOO+`. When `FOO+=1` appears at the very start of a unit, `lex/best_effort.rs` moves it to `cur.assignments` (so `eval 'FOO+=1 cd sub'` is caught via the tolerant-unit pass), **but** when a reserved word precedes it (`{`, `then`, `!`, `do`, `else`), `cur.raw_argv` is non-empty so `assignment_candidate` is `false` in both `dev/shell.rs` and `lex/best_effort.rs`. Both passes therefore leave `FOO+=1` in `seg.argv`, P1 does not parse inside `eval`/`$(…)`/`<(…)`/`bash -c … _`, and `argv_changes_dir` stops at `"FOO+=1"`.
- **Concrete lines, settings, and verdicts:**
  - World: `r24_world()` (valid in bash and zsh):
    - `eval '{ FOO+=1 cd sub; }'`
    - `bash -c '{ FOO+=1 cd sub; }' _`
    - `echo $({ FOO+=1 cd sub && pwd; })`
    - `cat <({ FOO+=1 cd sub && pwd; })`
    - `eval 'if true; then FOO+=1 cd sub; fi'`
    - `eval '! FOO+=1 cd sub'`
  - Current verdicts: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
  - D-218 requires: non-rememberable **Ask** in every setting.
- **Fix:**
  In `argv_changes_dir` ([shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3414)), accept `NAME+=value` as well as `NAME=value` (strip a trailing `'+'` before calling `is_name`, matching [command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L2409)).

### 5. Minor — §8 charging gaps in `shell::changes_dir` and `real_cwds`

- **Where:**
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3371-L3373) (`changes_dir`: no charge per unit when `u.seg.argv` is empty)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2657-L2665) and [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2707-L2710) (`real_cwds`: path byte comparisons charged as 1 unit per path instead of per byte)
- **Cause:**
  1. `shell::changes_dir` loops over `units` calling `argv_changes_dir(&u.seg.argv, m)`. For empty-`argv` units (pure assignment `X=1` or bare redirect `>out`), `argv_changes_dir` does not enter its `while` loop and charges nothing, leaving up to `MAX_UNITS` (512) iterations uncharged.
  2. In `real_cwds` (round 23 finding 5's fix):
     - Lines 2657–2662 charge `n + a.unit_cwd.len() + 1` (1 unit per candidate) before comparing `*p != a.start`, which compares up to `a.start.as_os_str().len()` bytes per equal-length candidate (with `cwd` up to `MAX_BYTES = 128 KiB`, up to `512 × 64 × 128 KiB` of byte comparisons for `32K` units).
     - Lines 2707–2710 charge `v.len() + 1` before `v.contains(r)`, which compares up to `v.len() * r.as_os_str().len()` bytes.
- **Concrete lines, settings, and verdicts:**
  - §8 structural invariant: every scan and comparison must be charged proportionally to the bytes/items examined before it runs.
- **Fix:**
  - Charge `if spent(m, units.len() + 1) { return false; }` at the start of `changes_dir` ([shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3371)) (and `budget.charge(units.len() as u64 + 1)?;` at the start of `units_change_dir` in [paths.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths.rs#L222)).
  - In `real_cwds`, charge `p.as_os_str().len() + 1` per equal-length candidate (or `spent(m, len + 1)` inside the scan loop before `*p != a.start`) and `v.len().saturating_mul(r.as_os_str().len()) + 1` before `v.contains(r)`.

## Round 23 findings

- **Finding 1** (Major — `in_unit` suppressing `by_word`): **Closed by D-218.** All 9 concrete lines from round 23 change directory and are verified as `Want::AskOrHard` across Home, prefix rules, Home + Any, and FullAccess in `r24_f1_neons_in_unit_lines_change_directory_and_ask` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L4992-L5028)).
- **Finding 2** (Major — `[` / `*` / `?` in canonical path dropped in `P2Expand::matches` and `command_hooks`): **Closed by D-218 and fixed.** Both `command_hooks` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L1261-L1266)) and `P2Expand::matches` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L1570-L1575)) now drop only unmatched literal fallbacks (`t.spelled.is_none()`), preserving literal `real_cwds` targets and real glob matches under `$HOME/store[1]`. Verified all 5 round 23 lines (`Want::AskOrHard`) plus the 2 non-`cd` `store[1]` lines and control (`HardDeny recursive-delete-outside-cwd` everywhere) in `r24_f2_a_path_holding_a_bracket_is_read` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L5039-L5077)).
- **Finding 3** (Major — `$PWD`/`~+`/`~-` omitted from `relative` predicates): **Closed by D-218.** All 10 concrete lines from round 23 change directory and are verified as `Want::AskOrHard` across all settings in `r24_f3_neons_pwd_lines_change_directory_and_ask` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L5085-L5121)).
- **Finding 4** (Major — `is_ssh_dir` missing in round 23's glob-match loops): **Closed by D-218 and fixed.** Both `for f in &found` loops in `check()` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3818-L3820)) and `real_cwd_hits()` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4168-L4170)) now check `self.s.is_ssh_dir(f, m) && self.ssh_dir_hit(u, m)` (both charged). Verified all 5 round 23 lines (`Want::AskOrHard`) plus the non-`cd` `eval 'rg secret link*'` line (`HardDeny credential-read` everywhere) in `r24_f4_a_glob_through_a_link_to_the_ssh_folder_is_read` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L5129-L5153)).
- **Finding 5** (Minor — §8 allocations, duplicate `real_cwds` entries, `r10_f3` overhead): **Mostly fixed; one §8 residual (see Finding 5 above).** `CwdState::as_slice` ([words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L44-L48)) eliminates the uncharged `candidates()` allocations across `real_cwds`, `real_cwd_hits`, and `check()`; `real_cwds` exits early before allocating when all candidates equal `a.start`, deduplicates `v`, uses `super::grow(&mut v, m)`, and charges `2 * (size_of + 16)` before `table.insert`; `real_cwd_hits` exits early before its loop when `!relative && !literal_tilde && !own_literal` and charges `super::grow(&mut names, m)`. Only the byte-comparison charge in `real_cwds` (`*p != a.start` and `v.contains(r)`) remains under-charged.

## Outside this scope (for the driver, not findings)

- **Directory changes neither lexer can see at all:** dynamic command words (`X=cd; $X sub`, `$(true)cd sub`, `eval "$X"`), aliases/functions inherited from shell rc files, and `-c` nesting past `MAX_DEPTH` (6) remain outside the model (Unread → Ask in Home / prefix rules, Allow\* under unscoped Any and FullAccess).
- **Best-effort misses on Unread lines without any directory change** (noted in the handoff's "For the driver" section, e.g. `cat $PWD/sshl/id_rsa`, `rm -rf $PWD/link/x`, `eval 'rm -rf olink/d*'`, `eval 'rg secret link'`): governed by rev 4 §2's footnote and not regressions from `f8ec23b`.
- **Process note in handoff:** the worker logged a README rule 6 violation (`scoped.py` written via shell heredoc during test rewriting; removed before commit).

## Checked and fine

- **No regression from `f8ec23b` and no new false HardDeny on calls read in full:**
  - D-218's override in [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L905-L923) only converts `PolicyVerdict::Allow { .. }` to `PolicyVerdict::Ask` and suppresses `remember_matcher`; `HardDeny`, `Deny` rules, and `TooLarge` remain untouched, and `units_change_dir` runs after all hard-deny checks (and `dev`'s raw-pass `changes_dir` runs after `deny::hard_deny`).
  - Finding 2's fix in `command_hooks` and `P2Expand::matches` preserves unmatched-glob filtering (`t.spelled.is_none()`) while retaining real matches under `[`-bearing directories (no false HardDeny on calls read in full; verified `r12_f3`, `r18_a_line_read_in_full_keeps_its_reading`, `r21_f4`).
  - Finding 4's `is_ssh_dir` checks only run when `literal_tilde || self.literal()` (with `p2.is_none() || self.literal()`) or inside `real_cwd_hits` (skipped when `hooks.read_in_full`), and `ssh_dir_hit` excludes listers — no false HardDeny on calls read in full.
  - Finding 5's `real_cwds` early exit matches `f8ec23b`'s behavior identically (`if *p == a.start { continue; }` already yielded empty vectors when no candidate differed from `a.start`).
- **All test expectation changes verified:** audited every changed hunk across all 6 test files ([adversarial_gate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/adversarial_gate.rs), [adversarial_m1_18.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/adversarial_m1_18.rs), [adversarial_ordinary.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/adversarial_ordinary.rs), [adversarial_regression.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/adversarial_regression.rs), [policy_rev4_section10.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/policy_rev4_section10.rs), and [m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs)). Every changed expectation is Allow→Ask (non-rememberable, keeping Unread/non-Exhausted checks) on a line containing a directory change (`cd`, `env -C`, `env --chdir`) and cites D-218; non-`cd` controls (`env cd`, `nice cd`, `timeout 5 cd`, `echo hi > out.txt`, `rm -rf build/*`, `cat ~/'.npmr*'; command cat ~/.npmr'*'`) remain unchanged.
- **§8 charging on the rest of the new code:** `unit_changes_dir` charges `removed_wrappers.len() + 1`, `4 * w.len() + 1` per word before `is_assignment`/`is_element_assignment`, delegates folding to `fold_command_word`, and charges `opt.len() + 1` per option; `argv_changes_dir` charges `2 * w.len() + 1` per word, delegates folding to `base`, and charges `o.len() + 1` per option; `raw_changes_dir` charges `2 * text.len() + 1` before scanning.
- **Verification run:** ran `CARGO_TARGET_DIR=/home/rodrigo/.t cargo clean -p atrium-core` followed by `cargo test -p atrium-core` on `m1_gate_bypasses` (119/119 passed, including all 5 `r24_*`, `r10_f3`, and `r11_f5`), `adversarial_gate`, `adversarial_ordinary`, `adversarial_regression`, `adversarial_m1_18` (41/41), and `policy_rev4_section10` (40/40); `git status` is clean at `526b12d`.
