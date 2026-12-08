Saved by the orchestrator from `.orchestration/logs/M1-52-review25-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`, 1212 s), on `agent/opus/M1-52-gate-policy-bypasses` @ `110e413` (round 25, D-219). Orchestrator verification on a merge with `dev` (`0b82005`): all green, 1397 passed, 0 failed.

# M1-52 review, round 25 (Neon)

## Verdict

**request changes**

Round 25 adds the D-219 conservative raw-text scan (`text_changes_dir`) as the floor for D-218, closes every concrete line listed in round 24's findings 1–4 (`r25_f1`–`r25_f4`), fixes round 24's §8 charging finding (finding 5) cleanly, introduces no regressions from `526b12d` or new false HardDenies on calls read in full, and updates test expectations strictly for D-219 Allow→Ask lines. However, because the precise scanners (`unit_changes_dir`, `argv_changes_dir`, `raw_changes_dir`) were left unchanged, four gaps in `text_changes_dir` (and in scanning `dev`'s decoded payload units) still let directory changes that P1 and/or `dev`'s lexer see reach **Allow** under **Home + Any** and **FullAccess** (3 Blockers, 1 Major).

## Findings

### 1. Blocker — `text_changes_dir` misses `env` combined short options longer than `CAP = 8` (`-iC…`, `-vC…`, `-iiiiiiiiC`) and attached `-S` payloads (`-S'--chdir…'`, `-S'--c…'`, `-S'-C…'`)

- **Where:**
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L484-L491) (`text_changes_dir`: `short` gates `head[1..].contains(&b'C')` on `t.len <= CAP` with `CAP = 8`; `chdir` and `long_prefix` only check the start of `head`, while dropping `'`/`"` fuses `-S` onto the payload's first word)
  - [command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L1992-L1999) and [command.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/command.rs#L2040-L2057) (`unit_changes_dir`), [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3384-L3403) (`raw_changes_dir`), [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3456-L3474) (`argv_changes_dir`), and [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4763) (`env_payloads_bounded`)
- **Cause:**
  GNU `env` (already modeled in `dev`'s `scan_env` / `env_cluster` at [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4353-L4413)) accepts both combined short options with an attached directory or repeated flags (`-iC./././sub`, `-vC./././sub`, `-iiiiiiiiC`) and attached `-S` split strings (`-S'--chdir sub ls'`, `-S'--chdir=sub ls'`, `-S'--c sub ls'`, `-S'-C./././sub ls'`, `-iS'--chdir sub ls'`). In `text_changes_dir`:
  1. Any short-option token with `t.len > 8` where `head[1] != b'C'` fails `t.len <= CAP`, so `-iC./././sub` (`len = 12`), `-vC./././sub` (`len = 12`), `-iiiiiiiiC` (`len = 10`), and `-S'-C./././sub` (dropped quotes → `-S-C./././sub`, `len = 13`) all set `short = false`.
  2. Dropping `'`/`"` without splitting fuses `-S` onto the first token of its payload, turning `-S'--chdir sub ls'`, `-S'--chdir=sub ls'`, `-S'--c sub ls'`, and `-iS'--chdir sub ls'` into `-S--chdir`, `-S--c`, and `-iS--chdir`; none starts with `--chdir`, matches `long_prefix`, or sets `short`.
  Because round 25 left the precise scanners unchanged, combining either spelling with round 24 finding 3's unfixed `env` routes (`FOO+=1 BAR+=/env`, `function env`, `coproc env`, or `words_of`'s `MAX_BRACE_RESULTS = 256` overflow via `{1..20}{1..20}`) returns `changes_dir == false` across all scanners.
- **Concrete lines, settings, and verdicts:**
  - World: `r24_world()` (`proj/sub` exists, ordinary; pure single-line ASCII):
    - `FOO+=1 BAR+=/env env -u X -iC./././sub ls`
    - `FOO+=1 BAR+=/env env -u X -vC./././sub ls`
    - `FOO+=1 BAR+=/env env -u X -iiiiiiiiC sub ls`
    - `FOO+=1 BAR+=/env env -S'--chdir sub ls'`
    - `FOO+=1 BAR+=/env env -S'--chdir=sub ls'`
    - `FOO+=1 BAR+=/env env -S'--c sub ls'`
    - `FOO+=1 BAR+=/env env -iS'--chdir sub ls'`
    - `FOO+=1 BAR+=/env env -u X -S'-C./././sub ls'`
    - `function env { env -iC./././sub ls; }; env`
    - `function env { env -iiiiiiiiC sub ls; }; env`
    - `function env { env -S'--chdir sub ls'; }; env`
    - `function env { env -S'-C./././sub ls'; }; env`
    - `coproc env { env -iC./././sub ls; }`
    - `coproc env { env -S'--chdir sub ls'; }`
    - Overflow route (`MAX_BRACE_RESULTS = 256`):
      - `echo {1..20}{1..20}; nice env -i\C./././sub ls`
      - `echo {1..20}{1..20}; env -u X -i\C./././sub ls`
      - `echo {1..20}{1..20}; env -S'--c""hdir sub ls'`
  - Current verdicts: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
  - D-218 / D-219 require: non-rememberable **Ask** in every setting.
- **Fix:**
  In `text_changes_dir` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L458-L531)):
  1. Track `saw_cap_c: bool` for any byte `b'C'` at index `>= 1` of a token with `head[0] == b'-' && head[1] != b'-'` (no `t.len <= CAP` cap), and use `t.saw_cap_c` in `short`.
  2. For any token starting with `b'-'`, also track a fixed-size state/window for the substrings `b"--chdir"` (sets `chdir`) and `b"--c"` (sets `short_c`, requiring `env`) so attached `-S'--chdir…'`, `-S'--c…'`, and `-iS'--chdir…'` are caught in one O(n) zero-alloc pass.

### 2. Blocker — `text_changes_dir` drops `\` and splits on `\n`, breaking POSIX backslash-newline (`\<newline>`) line continuations that all three lexers join

- **Where:**
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L494-L505) (`text_changes_dir` drops `b'\\'` unconditionally and then splits the token on the following `b'\n'`)
  - [lex.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/lex.rs#L1090-L1093), [best_effort.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/lex/best_effort.rs#L961-L969), and [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1113-L1120) & [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1164-L1173) (all three Atrium lexers delete `\<newline>` and assemble the intact `cd`/`pushd`/`popd`/`chdir`/`env`/`-C`/`--chdir` word)
- **Cause:**
  In `sh`, `bash`, `dash`, and `zsh` (and in P1, `lex/best_effort.rs`, and `dev/shell.rs`), `\<LF>` is a line continuation deleted before tokenization, so `c\<LF>d` is `cd`, `-\<LF>C` is `-C`, and `-\<LF>-ch\<LF>dir` is `--chdir`. `text_changes_dir` ignores `\` and then splits on `\n`, turning `c\<LF>d` into separate tokens `"c"` and `"d"`, `-\<LF>C` into `"-"` and `"C"`, and `-\<LF>-ch\<LF>dir` into `"-"`, `"-ch"`, `"dir"`. Combined with any of round 24's unfixed precise-scanner gaps (findings 1, 3, or 4), all scanners return `false`.
- **Concrete lines, settings, and verdicts:**
  - World: `r24_world()` (`<LF>` denotes a literal newline byte `\n`):
    - `time -p c\<LF>d sub` (and `time -p pu\<LF>shd sub`, `time -p po\<LF>pd`, `time -p ch\<LF>dir sub`, `time -p { c\<LF>d sub; }`)
    - `function f { c\<LF>d sub; }; f`
    - `coproc MYP { c\<LF>d sub; }`
    - `repeat 1 c\<LF>d sub`
    - `{ true; } always { c\<LF>d sub; }`
    - `exec -aa c\<LF>d sub`
    - `eval '{ FOO+=1 c\<LF>d sub; }'` and `bash -c '{ FOO+=1 c\<LF>d sub; }' _`
    - `sh -c "time -p c\<LF>d sub"` and `sh <<EOF<LF>time -p c\<LF>d sub<LF>EOF`
    - `FOO+=1 BAR+=/env env -u X -\<LF>C sub ls`
    - `FOO+=1 BAR+=/env env -u X -\<LF>-ch\<LF>dir sub ls`
    - `function env { env -\<LF>C sub ls; }; env`
    - `echo {1..20}{1..20}; nice env -\<LF>C sub ls`
  - Current verdicts: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
  - D-218 / D-219 require: non-rememberable **Ask** in every setting.
- **Fix:**
  In `text_changes_dir` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L493-L505)), track `prev_bs: bool`: set `prev_bs = true` on `b'\\'` and, when `b == b'\n' && prev_bs`, skip the `\n` without splitting the token (resetting `prev_bs = false` on any non-`\` byte; this also covers double-quoted nested continuations such as `sh -c "time -p c\\<LF>d sub"`).

### 3. Blocker — `dev`'s lexer decodes `printf` / `echo -e` payloads into real `cd`/`env -C` units (`payload_units`), bypassing `text_changes_dir` and hitting round 24's unfixed `argv_changes_dir` gaps

- **Where:**
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L560) (`text_changes_dir` runs only on the top-level raw `line`, never on payloads `dev`'s lexer derives)
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2674-L2716) & [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1930-L1964) (`output_texts` / `echo_printf_texts` decode `printf` / `echo -e` outputs and lex them into `a.units`)
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3371-L3377) and [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3412-L3479) (`changes_dir` reads only `u.seg.argv` with round 24's unfixed `argv_changes_dir`, ignoring `u.eff` and missing `time -p`, `function`, `FOO+=1`, `exec -aa`, and `BAR+=/env env -u X`)
- **Cause:**
  `dev/shell.rs` decodes `printf` (`%s`, `\143\144`) and `echo -e` (`\x63\x64`) outputs fed to `eval`, `sh -c`, `source <(…)`, and `… | sh` and lexes them into real `Unit`s in `a.units` (control: `eval "$(printf '%s%s sub' c d)"` already asks under FullAccess via `shell::changes_dir` even though `text_changes_dir` returns `false`). When the decoded payload uses any prefix round 24's `argv_changes_dir` misses (`time -p`, `function`, `{ FOO+=1 … }`, `exec -aa`, `FOO+=1 BAR+=/env env -u X -C`), `dev`'s lexer explicitly sees the directory-changing unit (e.g., `u.seg.argv = ["time", "-p", "cd", "sub"]`, `u.eff = ["cd", "sub"]`), yet `text_changes_dir` sees only the undecoded `printf`/`echo` source and `argv_changes_dir` returns `false`.
- **Concrete lines, settings, and verdicts:**
  - World: `r24_world()` (single-line ASCII):
    - `eval "$(printf 'time -p %s%s sub' c d)"`
    - `sh -c "$(printf 'time -p %s%s sub' c d)"`
    - `eval "$(printf 'time -p \143\144 sub')"`
    - `eval "$(echo -e 'time -p \x63\x64 sub')"`
    - `eval "$(printf 'function f { %s%s sub; }; f' c d)"`
    - `eval "$(printf '{ FOO+=1 %s%s sub; }' c d)"`
    - `eval "$(printf 'exec -aa %s%s sub' c d)"`
    - `source <(printf 'time -p %s%s sub' c d)`
    - `printf 'time -p %s%s sub' c d | sh`
    - `eval "$(printf 'FOO+=1 BAR+=/env env -u X -%s sub ls' C)"`
  - Current verdicts: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
  - D-218 requires: non-rememberable **Ask** in every setting (every one of these units is seen by `dev`'s lexer).
- **Fix:**
  In `shell::changes_dir` ([shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3371-L3377)), apply the same conservative D-219 token check (charged per word before scanning) across every word of `u.seg.argv` and `u.eff` of every unit in `units` (checking CR-19 `base(w, m)` against `cd`/`chdir`/`pushd`/`popd`/`env`, plus the `-…C…` / `--c…` / `--chdir…` checks from Finding 1). That closes every directory change `dev`'s lexer produces — including decoded `printf`/`echo` payloads and `u.eff` — with no grammar-chasing.

### 4. Major — `text_changes_dir` uses ASCII-only case folding and misses CR-19's `ſ` (U+017F) → `s` fold (`puſhd`)

- **Where:**
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L482) (`NAMES.iter().any(|n| n.eq_ignore_ascii_case(last))`)
  - Compare [lex.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/lex.rs#L2517-L2520) (`fold_command_bytes`: `U+017F` → `s`) and [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2188) (`base` uses `FoldRules::REV4`)
- **Cause:**
  Contract rev 4 §4–§5 defines CR-19 command-word folding to fold `ſ` (U+017F, UTF-8 `0xC5 0xBF`) to `s`. Both P1 (`fold_command_word`) and `dev` (`base` and `cd_effect`) fold `puſhd` to `pushd` (plain `puſhd sub` already asks under D-218). `text_changes_dir` only does ASCII case folding, so `puſhd` / `PUſHD` / `/usr/bin/puſhd` behind any round-24 prefix bypasses all scanners. Notably, single-quoted `'puſhd'` is inside P1's model (§3), so `repeat 1 'puſhd' sub` is Clear and also allowed under `repeat` prefix/exact rules.
- **Concrete lines, settings, and verdicts:**
  - World: `r24_world()`:
    - `time -p puſhd sub` (and `time -p 'puſhd' sub`)
    - `function f { puſhd sub; }; f`
    - `repeat 1 puſhd sub` and `repeat 1 'puſhd' sub`
    - `eval '{ FOO+=1 puſhd sub; }'`
    - `exec -aa puſhd sub`
  - Current verdicts: **Allow** under **Home + Any** and **FullAccess**; `repeat 1 'puſhd' sub` is also **Allow** under **Home + `["repeat"]` prefix rule** and **Home + exact rule**, and is rememberable in Home.
  - D-218 / D-219 require: non-rememberable **Ask** in every setting.
- **Fix:**
  In `text_changes_dir`, map the two-byte UTF-8 sequence `0xC5 0xBF` (U+017F `ſ`) to `b's'` when updating `tok.last` (zero allocation, O(1) state), and with Finding 3's `base()` scan in `shell::changes_dir` both raw text and lexed units stay aligned with CR-19.

## Round 24 findings

- **Finding 1** (Blocker — reserved-word / compound prefixes `time -p`, `function … {`, `coproc NAME {`, `repeat N`, zsh `always`): **closed** for all 12 listed lines via `text_changes_dir` (`r25_f1_a_directory_change_behind_a_reserved_word_asks`); underlying precise-scanner gaps remain reachable via Findings 2, 3, and 4 above.
- **Finding 2** (Blocker — `$(command -v cd) sub`, `` `command -v cd` sub ``, `whence`, `$(command -v command|builtin) cd sub`): **closed** for all 8 listed lines (`r25_f2_a_substituted_cd_asks`).
- **Finding 3** (Blocker — `env -C`/`--chdir` and `exec -aa` spellings): **closed** for all 12 listed lines (`r25_f3_env_chdir_spellings_ask`), **and the overflow route is real** (only closed for the round-24 spellings, still open for Findings 1 and 2). The 8 `echo {1..1000}; …` lines did not trigger `walk.overflow` on `526b12d` because `brace_sequence("1..1000")` hits `MAX_SEQUENCE = 64` ([words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L596)) and returns `None`, which `brace_expand` turns into `continue` ([words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L480-L483)) without setting `overflow`. Using a brace product exceeding `MAX_BRACE_RESULTS = 256` with each sequence ≤ 64 — e.g., `echo {1..20}{1..20}; …` (400 > 256) — returns `None` from `brace_expand` ([words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L523-L525)), sets `walk.overflow = true` with `structural = false`, wipes `a.units` empty ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1261-L1268)), and routes to `raw_changes_dir` ([mod.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L371-L372)); `text_changes_dir` closes round 24's spellings under `{1..20}{1..20}` while Findings 1 and 2 still bypass it.
- **Finding 4** (Major — `NAME+=value` after a reserved word in `eval`/`bash -c _`/`$(…)`/`<(…)`): **closed** for all 6 listed lines (`r25_f4_an_append_assignment_before_cd_asks`); underlying `argv_changes_dir` gap remains reachable via Findings 2, 3, and 4 above.
- **Finding 5** (Minor — §8 charging gaps in `shell::changes_dir`, `paths::units_change_dir`, and `real_cwds`): **fixed.** `shell::changes_dir` ([shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3373)) charges `units.len() + 1` up front, `paths::units_change_dir` ([paths.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths.rs#L228)) charges `units.len() as u64 + 1` up front, and `real_cwds` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2657-L2676), [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2719-L2723)) charges candidate path bytes (`bytes + n + 1`) before comparing against `a.start` and `(v.len() + 1).saturating_mul(r.as_os_str().len() + 1)` before `*r == *p || v.contains(r)`.

## Outside this scope (for the driver, not findings)

- **Directory changes neither lexer can see at all:** dynamic command words (`X=cd; $X sub`, `eval "$X"`), brace-expanded command words (`c{d..d} sub`, `env -{C..C} sub ls`), GNU `env -S` `\_` space escapes (`env -S '-i\_-C\_sub\_ls'`, `env -S '-i\_--chdir\_sub\_ls'`), `find -execdir` (not on D-218's list), aliases/functions from shell rc files, and `-c` nesting past `MAX_DEPTH` (6).
- **D-219 accepted false asks:** non-directory-changing lines containing a `cd`/`pushd`/`popd`/`chdir`/`--chdir` token (`grep cd notes.txt`, `echo popd`, `git log --grep=cd`, `echo --chdir`, `env cd sub`, `nice cd sub`, `timeout 5 cd sub`, `command -v cd`) now ask by design under D-219 (`r25_d219_false_asks_are_accepted`).

## Checked and fine

- **No regression from `526b12d` and no new false HardDeny on calls read in full:**
  - `text_changes_dir` runs on `ToolSubject::Command` after the structural `MAX_BYTES` cap ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L549-L560)) and only seeds `changes_dir` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L878)), which can only turn `PolicyVerdict::Allow` into non-rememberable `PolicyVerdict::Ask` after `decide` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L1009-L1027)). HardDeny, Deny rules, and TooLarge are untouched; when `text_changes_dir` is true it only skips the redundant `changes_dir`/`units_change_dir` scans and never skips P1, P2, or `deny::hard_deny`.
  - No early return in `evaluate_command` can produce `Allow` (`finalize_too_large`, `deny_after_parse_exhaustion`, `finalize_exhausted_or_ask`).
- **All test expectation changes audited:** only [m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs) changed existing expectations (`r1_f1`, `r2_f1`, `r11_f2`, `r12_f3`, and `r24_d218` controls). Every changed row is Allow→Ask (`d218_clear_rows` / `AskFixed`) on a line containing a `cd` token (`env cd`, `nice cd`, `timeout 5 cd`, `/usr/bin/command cd`, `COMMAND cd`, `echo cd`, `grep cd`, `command -v cd`) and cites `D-219`; non-`cd` controls (`ls sub`, `cat sub/x`) remain `Allow`.
- **Round 23 findings 2, 4, 5 fixes and §8 charging across all scans:**
  - `command_hooks` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L1354-L1364)) and `P2Expand::matches` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L1664-L1677)) keep real matches in `[`-bearing canonical paths and drop only unmatched glob fallbacks.
  - `is_ssh_dir` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1802-L1812)) charges via `lower` and `spent(m, pl.len())` before checking `/.ssh` in both glob loops.
  - `text_changes_dir` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L451-L453)) charges `text.len() as u64 + 1` before its single zero-allocation byte pass and fails closed to `true` on exhaustion; `units_change_dir`, `unit_changes_dir`, `check_command_noting_cd`, `changes_dir`, `argv_changes_dir`, `raw_changes_dir`, and `real_cwds` all charge before doing work.
- **Verification run:** ran `CARGO_TARGET_DIR=/home/rodrigo/.t cargo clean -p atrium-core` followed by `cargo test -p atrium-core` on `m1_gate_bypasses` (124/124 passed, including all five `r25_*`, `r24_*`, `r4_f1_f2`, `r9_f4`, `r10_f3`, and `r11_f5`), `adversarial_gate` (25/25), `adversarial_ordinary` (16/16), `adversarial_regression` (57/57), `adversarial_m1_18` (41/41), and `policy_rev4_section10` (40/40); `git status` is clean at `110e413`.
