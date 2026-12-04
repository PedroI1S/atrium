Saved by the orchestrator from `.orchestration/logs/M1-52-review5-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `96dd5a53`. Before the review, the orchestrator's verification on a merge with `dev` passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1293 passed / 0 failed; policy suites as fast as `dev` measured at the same moment. All three round 4 findings are confirmed fixed; the five round 5 findings are minor (no bypass to Allow): four are false HardDenies from shell forms that move the cwd without `cd`, one is §8 charging. None has been reproduced by a run yet.

# M1-52 review, round 5 (Neon)

## Verdict

**request changes** (5 minor findings under D-120; all three round 4 findings themselves are fixed, and no security escalation or regression outside M1-52 was found).

## Findings

### 1. Globbed options of `command` and `builtin` move the cwd while P2 keeps it known (false HardDeny)

- **Severity:** minor (§1 "over-approximation never produces a hard-deny hit", §2, §5, D-201)
- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1508-L1513) (`may_change_cwd`), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1669-L1688) (`command_at`), interacting with [units.rs](crates/atrium-core/src/policy/v4/units.rs#L570-L583) (`parse_wrapper_prefix`)
- **Cause:**
  1. For `command ?- cd sub; cat x`, P1 strips bare `command` into `unit.removed_wrappers` (because `?-` does not start with `-`), leaving `unit.argv = ["?-", "cd", "sub"]`. `may_change_cwd` never inspects `unit.removed_wrappers`; `command_at` gets `read_glob("?-") == Some(false)` (no listed builtin ends in `-`), returns `CommandAt::Plain { at: 0, read_to: 0 }`, and `may_change_cwd` returns `Ok(false)` (since `p1_parens` is false).
  2. For `builtin ?- cd sub; cat x` and `command -p ?- cd sub; cat x`, `command_at`'s option loop (`b.len() > 1 && b[0] == b'-'`) breaks on `?-`, after which the outer loop gets `read_glob("?-") == Some(false)` and returns `CommandAt::Plain`.
  In POSIX `sh`/`dash`, `bash`, and `zsh`, pathname expansion turns `?-` into `--` when `./--` exists, so `command -- cd sub` (and `builtin -- cd sub`, `command -p -- cd sub`) runs the builtin `cd sub` in the current shell.
- **Concrete command lines & setting:**
  - Fixture (`b3_world`): `proj/x -> ~/.ssh/id_rsa`, `proj/sub/x = "hello"`, ordinary file `proj/-- = ""`.
  - Lines: `command ?- cd sub; cat x`, `builtin ?- cd sub; cat x`, `command -p ?- cd sub; cat x`.
  - Settings: Home, Home + unscoped Any rule, FullAccess.
  - **Current verdict:** `HardDeny("credential-read")` in every setting (P2 keeps `cwd_state = Known(".../proj")` and resolves `proj/x`; `dev` has no hit).
  - **Contract verdict:** `Ask` (Unread) in Home (and under prefix/exact rules), `Allow*` under unscoped Any and FullAccess — never `HardDeny`.
- **Fix:**
  - In `command_at`'s `time | builtin | command | exec` option loop, if an operand is a glob pattern (`read_glob(opt, budget)?.is_some()`), set `*sets_state = true` and return `Ok(CommandAt::MayMove)`.
  - In `may_change_cwd`, if `unit.removed_wrappers` contains a `WrapperKind::Command` whose `words` does not end with `--` and `unit.argv.first()` is a glob pattern (`read_glob`), set `*sets_state = true` and return `Ok(true)`. (None of `policy_rev4_properties`, `adversarial_fuzz_disk`, `policy_rev4_section10`, or `adversarial_policy` pairs `command`/`builtin` with a glob command word.)

### 2. In-line state-setting forms that move the cwd with no `cd` are missed (`print -v`, braced/globbed `printf` option, compound array/hash assignments)

- **Severity:** minor (§1, §2, §5, D-201)
- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1554-L1576) (`SETS_STATE`), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1642-L1646) (`is_assignment`), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1706-L1717) (`printf`), and [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12148)
- **Cause:**
  1. **zsh `print -v`:** `print` (zsh's builtin `print -v NAME …`, which assigns to parameters including `options[autocd]` and `functions[ls]`, optionally after other flags like `-r`) is absent from `SETS_STATE`.
  2. **Braced or globbed `printf` option:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1713) checks only `(b.first() == Some(&b'-') && b != b"--") || has_live_expansion(first)`, missing `has_unquoted_brace(first)` and `first.has_unquoted_glob()`.
  3. **Compound array/hash assignments:** [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L72-L77) splits words at `(`, so `options+=(autocd on)` lexes as `argv = ["options+=", "autocd" (after_paren), "on"]` and `functions+=(ls 'cd sub')` as `["functions+=", "ls" (after_paren), "cd sub"]`. `command_at` matches `is_assignment(b"options+=")` / `is_assignment(b"functions+=")` and skips it as a scalar assignment, classifies `"autocd"` / `"ls"` as `Plain`, and `may_change_cwd` returns `Ok(false)` (`"cd sub"` folds to `"cd sub"`, not `"cd"`). Note also that [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12148) passes `&[b"cdpath+=(/tmp)"]` as a single word, which `lex.rs` never emits.
- **Concrete command lines & setting:**
  - Fixture (`b3_world`): `proj/x -> ~/.ssh/id_rsa`, `proj/sub/x = "hello"`, plus ordinary file `proj/-v = ""` for the globbed `printf` row.
  - Lines:
    - `print -v 'options[autocd]' on; sub; cat x`
    - `print -v 'functions[ls]' 'cd sub'; ls; cat x`
    - `printf {-v,'options[autocd]'} on; sub; cat x`
    - `printf ?v 'options[autocd]' on; sub; cat x`
    - `options+=(autocd on); sub; cat x`
    - `functions+=(ls 'cd sub'); ls; cat x`
    - `functions=(ls 'cd sub'); ls; cat x`
  - Settings: Home, Home + unscoped Any rule, FullAccess.
  - **Current verdict:** `HardDeny("credential-read")` in every setting (P2 keeps `cwd_state = Known(".../proj")` and resolves `proj/x`; in zsh each line sets `options[autocd]=on` or `functions[ls]='cd sub'`, moves into `proj/sub`, and reads ordinary `proj/sub/x`).
  - **Contract verdict (§1, §2, §5, D-201):** `Ask` (Unread) in Home (and under prefix/exact rules), `Allow*` under unscoped Any and FullAccess — never `HardDeny`.
- **Fix:**
  - Add `"print"` to `SETS_STATE` (which also covers `[p]rint` via `read_glob`; no test outside M1-52 runs `print` as a command word).
  - In `command_at`'s `printf` check, also match `has_unquoted_brace(first) || first.has_unquoted_glob()` (charging for the extra scans).
  - In `command_at`'s `is_assignment` branch, if `w.literal_bytes().ends_with(b"=")` and `argv.get(i + 1).is_some_and(Word::after_paren)` (a compound `NAME=(…)` / `NAME+=(…)` assignment where P1 dropped `(` right after `=`), set `*sets_state = true` and return `Ok(CommandAt::MayMove)` instead of skipping it. Update the p2 unit test to pass the real split words (`"cdpath+="`, `"/tmp"` marked `after_paren`) and add the `with_cd = false` rows.

### 3. Assigning parameter expansions (`${var=val}` / `${var:=val}` / `${var::=val}`) in operands, assignment values, redirect targets, and after `set --` move the cwd without `cd` (and `harmless_set_units` / `set_may_move` stop at `--`)

- **Severity:** minor (§1, §2, §5, D-201)
- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L141-L164) (`harmless_set_units`), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1514-L1544) (`may_change_cwd`), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1642-L1646) (`command_at`), and [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1786) (`set_may_move`)
- **Cause:**
  - The handoff assumes assigning parameter expansions (`${X:=…}`, `${(P)…}`) are covered by `p1_unread` because `p1_unread` stops any later `cd`. In zsh, `${options[autocd]::=on}` and `${functions[ls]=cd sub}` (or `${functions[ls]:=cd sub}`) execute in the current shell during word expansion and make a later non-`cd` unit (`sub`, `ls`) move the cwd.
  - Because these expansions contain no parentheses (`p1_parens == false`), `may_change_cwd` never checks `has_live_expansion` on operands (`echo`), never inspects `unit.redirects` targets (`true < …`), skips `X=${…}` in `command_at`'s `is_assignment` branch, and `set_may_move` breaks at `--` without inspecting words after `--`.
  - Breaking at `--` in `set_may_move` also causes `harmless_set_units` to classify `set -- ${options[autocd]::=on}` and ``set -- `touch evil` `` as harmless non-writers (`unit_is_possible_writer` returns `false`, so at the P2 level a following unit receives no `AfterPossibleWriter` taint and a `cd` isn't blocked by `earlier_writer`).
- **Concrete command lines & setting:**
  - Fixture (`b3_world`): `proj/x -> ~/.ssh/id_rsa`, `proj/sub/x = "hello"`.
  - Lines:
    - `echo ${options[autocd]::=on}; sub; cat x`
    - `echo ${functions[ls]='cd sub'}; ls; cat x`
    - `set -- ${options[autocd]::=on}; sub; cat x`
    - `X=${options[autocd]::=on}; sub; cat x`
    - `true < ${options[autocd]::=on}; sub; cat x`
  - Settings: Home, Home + unscoped Any rule, FullAccess.
  - **Current verdict:** `HardDeny("credential-read")` in every setting (P2 leaves `cwd_state = Known(".../proj")` and resolves `proj/x`; in zsh each line sets `options[autocd]=on` or `functions[ls]='cd sub'`, moves into `proj/sub`, and reads ordinary `proj/sub/x`).
  - **Contract verdict (§1, §2, §5, D-201):** `Ask` (Unread) in Home (and under prefix/exact rules), `Allow*` under unscoped Any and FullAccess — never `HardDeny`.
- **Fix:**
  - Add a charged single-pass helper `has_param_assign(w: &Word) -> bool` that detects a live (`Unquoted` or `DoubleQuoted`) `$` followed by `{` and `=` in the same word (covers `${…=…}`, `${…:=…}`, `${…::=…}`, `${(P)…=…}` without matching `cat ${X}`, `${HOME}/…`, or `set -- -J $X *`, so `policy_rev4_properties` property 2, `adversarial_fuzz_disk`, and [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12045) stay unchanged).
  - Check `has_param_assign` on every word of `unit.argv` (including assignment values in `command_at` and words after `set --`) and every file-redirect target in `unit.redirects`, setting `*sets_state = true` and returning `Ok(true)` from `may_change_cwd`.
  - In `harmless_set_units`, also require that no word in `u.argv` has `has_live_expansion(w)` (charged), so ``set -- `touch evil` `` and `set -- ${…}` are never classified as non-writers.

### 4. zsh glob qualifiers `(e:'cd sub':)` and `(+cd)` move the cwd in the current shell while P2 keeps it known

- **Severity:** minor (§1, §2, §5, D-201)
- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1514-L1544) (`may_change_cwd`) and [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2156-L2174)
- **Cause:** In default zsh (`BARE_GLOB_QUAL` on), a glob qualifier `(...)` attached directly to an operand evaluates code in the current shell (`(e:'cd sub':)` / `(oe:…:)`) or calls a shell builtin/function in the current shell (`(+cd)`, which runs `cd` to `$HOME`). P1 drops `(` and `)` and marks the qualifier text as `after_paren`: `echo sub(e:'cd sub':)` produces `argv = ["echo", "sub", "e:cd sub:" (after_paren)]`, and `echo sub(+cd)` produces `["echo", "sub", "+cd" (after_paren)]`. Neither `"e:cd sub:"` nor `"+cd"` matches `command_at`'s tables, `OPENS_BODY`, or `MAY_MOVE_CWD`, so `may_change_cwd` returns `Ok(false)`.
- **Concrete command lines & setting:**
  - Fixture (`b3_world`): `proj/x -> ~/.ssh/id_rsa`, `proj/sub/x = "hello"` (and no `home/x`).
  - Lines: `echo sub(e:'cd sub':); cat x`, `echo *(e:'cd sub':); cat x`, `echo sub(+cd); cat x`.
  - Settings: Home, Home + unscoped Any rule, FullAccess.
  - **Current verdict:** `HardDeny("credential-read")` in every setting (P2 keeps `cwd_state = Known(".../proj")` and resolves `proj/x`; in zsh `sub(e:'cd sub':)` enters `proj/sub` and `sub(+cd)` enters `$HOME`, so `cat x` never reads `proj/x`).
  - **Contract verdict (§1, §2, §5, D-201):** `Ask` (Unread) in Home (and under prefix/exact rules), `Allow*` under unscoped Any and FullAccess — never `HardDeny`.
- **Fix:** In [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2156-L2174), record (e.g. via a `pub(crate)` flag on `Word` like `after_paren`, or distinguishing a word-attached `(` where the immediately preceding byte was not whitespace/operator/`$`) when a single `(` is attached directly to a preceding word; treat such a unit in `may_change_cwd` as `MayMove` and `sets_state = true`. (This catches both zsh glob qualifiers `sub(…)`/`*(…)` and compound assignments `options+=(…)` while leaving `(cat f)`, `cat $(echo f)`, `cat <(cat f)`, and `case a in a) cat f;; esac` untouched, so `policy_rev4_properties` and `adversarial_fuzz_disk` are unaffected.)

### 5. §8 uncharged / undercharged scans and uncharged `Vec::collect` growth in `read_glob`, `command_at`, and `set_may_move`

- **Severity:** minor (§8: "Every stage charges it **before** doing the work, with one unit per byte scanned or copied and per matcher step. **Allocations** are charged by size before they are made.")
- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1942-L1948) (`read_glob`), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1641-L1676) (`command_at`), and [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1771-L1776) (`set_may_move`)
- **Cause:**
  1. `read_glob` calls `w.has_unquoted_glob()` at line 1943 (scanning up to `w.len()` bytes) **before** charging `budget`. Calling `glob_may_name(&unquoted(&b"a".repeat(128 * 1024)), &mut ComputeBudget::new(0, 0))` scans 128 KiB and returns `Ok(false)` instead of `Err(Exhausted)`.
  2. `command_at` charges `w.len() + 1` once at line 1641, then performs up to five separate linear scans of `w` (`is_assignment` up to `2 * len`, `is_element_assignment` up to `len`, `has_live_expansion`, `has_unquoted_brace`, and `read_glob`'s uncharged `has_unquoted_glob`); similarly lines 1672–1675 charge `opt.len() + 1` once for both `has_live_expansion(opt)` and `has_unquoted_brace(opt)`.
  3. `set_may_move` lines 1771–1776 charge `budget.charge_alloc(b.len())` once and then build `Vec<u8>` via `b.iter().filter(...).map(...).collect()`. Because `Filter` has lower `size_hint` 0, `Vec` grows geometrically from 0, allocating up to `2 * b.len()` capacity and copying ~`2 * b.len()` bytes across reallocations without charging for the copies or extra capacity.
- **Concrete input & verdict:**
  - `glob_may_name(&unquoted(&b"a".repeat(128 * 1024)), &mut ComputeBudget::new(0, 0))`: currently scans 131,072 bytes and returns `Ok(false)`; §8 requires charging `w.len() + 1` before scanning and returning `Err(Exhausted)` (`Ask` in every setting).
  - `set -o <100 KiB 'a's>`: currently charges 100 KiB allocation and 4× compute while `collect()` allocates 128 KiB and copies ~128 KiB across reallocations; §8 requires charging every scan, copy, and allocation before it happens.
- **Fix:**
  - Charge `budget.charge(w.len() as u64 + 1)?` at the top of `read_glob` before `w.has_unquoted_glob()`.
  - In `command_at`, charge for the actual number of passes over `w` and `opt` (or combine the byte scans into a single charged pass).
  - In `set_may_move`, fold the option name into a stack-allocated `[u8; 8]` (the longest `SET_SAFE_NAMES` entry is `"pipefail"`, 8 bytes; any filtered name longer than 8 bytes immediately returns `CommandAt::MayMove`), eliminating the heap allocation and reallocations altogether.

## Round 4 findings

*(Note: reading `docs/agents/reviews/M1-52-gate-policy-bypasses-round4.md` in `/Users/pedro/Harness` was blocked by the worktree path hook, so round 4's items were verified against [M1-52-gate-policy-bypasses.md](docs/agents/handoffs/M1-52-gate-policy-bypasses.md#L508-L679), commits `7c207dd4..96dd5a53`, and the code/tests.)*

- **Finding 1 (major, §8 — quadratic search for `]` in `glob_atoms`):** **fixed.** `glob_atoms` sets `no_close = true` after the first failed search, visits every byte at most `3 × len` times (verified analytically and by `m1_52_r4_glob_reading_is_linear_and_a_superset`), handles `]` right after `[`/`[!`/`[^` and `[:`/`[=`/`[.` inside bracket expressions as a true superset, and `r4_f1_f2_long_lines_stay_within_the_budget` verifies 25,000 `[` stays within budget (`AskUnread` / `Allow` / `Allow`). (The pre-`has_unquoted_glob` charge omission in `read_glob` is reported above as Finding 5.)
- **Finding 2 (minor, §8 — quadratic rescan of `after_paren` marks in `may_change_cwd`):** **fixed.** `command_at` returns `read_to` and `may_change_cwd` skips marked words already read past (`j > read_to`), while `set_may_move` stops before any marked word. Proved linear by `m1_52_r4_linear_marks_and_more_forms_that_move_the_cwd` (2,000 marks and 1,000 `set -e` marks) and covered end-to-end at 100 groups in `r4_f1_f2_long_lines_stay_within_the_budget` (where `dev` also fits; 150+ groups exhausts `dev` too).
- **Finding 3 (minor — more cwd-moving forms):** **fixed** for all 13 round-4 forms (dynamic options of `command`/`builtin`/`exec`/`time`, brace expansion in command position and `case` arms, globbed `command`/`builtin`/`exec`/`set`/`noglob`/`nocorrect`, `repeat`, `emulate`, `setopt`, `unsetopt`, `set -o autocd`/`set -J`/`set -G`, plus `shopt`, `enable`, `disable`, `autoload`), tested in `r4_f3_more_forms_that_move_the_cwd_make_it_unknown`, `r4_f3_harmless_set_keeps_the_cwd_known`, and `m1_52_r4_linear_marks_and_more_forms_that_move_the_cwd`. Residual neighboring forms are reported above as Findings 1–4.

## Checked and fine

- **Owned paths:** `git diff --stat 54a47d1d..HEAD` touches only `crates/atrium-core/src/policy/` (excluding `ledger.rs`), its unit tests, `crates/atrium-core/tests/m1_gate_bypasses.rs`, and the handoff; `a4e4c89f..HEAD` touches only [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs), [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs), [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs), and [M1-52-gate-policy-bypasses.md](docs/agents/handoffs/M1-52-gate-policy-bypasses.md).
- **`glob_atoms` linearity and superset soundness:** Every byte is visited at most 3 times (once by the outer loop, once by at most one bracket scan since closed classes jump `k = j + 1` and an unclosed `[` sets `no_close = true`, and at most once as the `j + 1` peek after `[`). All bracket edge cases (`[]c]d`, `[!]x]d`, `[^]x]d`, `[[:alpha:]]d`, `[!']']d`, `[[c]d`, unclosed `[`/`[[`) produce a sound superset of sh/bash/zsh matches, and `fixed > name.len()` is a valid early-out for the DP matcher.
- **Monotone `ctx.state_set` propagation across scopes:** `ExecCtx::state_set` is monotone across `exec_unit_sequence` calls (including `-c` children, pipelines, `&&`/`||`, subshells, and functions), `may_follow` checks `!state_set_before`, and `MOVES_CWD_ONLY` (`cd`, `chdir`, `pushd`, `popd`) keeps `cd sub && cd deep` followable. Plain assignments (`CDPATH=…`), `export`/`declare`/`typeset`/`local`/`readonly`/`read`/`printf -v`, and element assignments (`options[autocd]=on`, `functions[cd]=:`, `BASH_ALIASES[cd]=:`) all block a later `cd` (verified in `r4_state_set_earlier_in_the_line_makes_a_later_cd_unknown` and `m1_52_r4_state_set_earlier_blocks_a_later_cd`).
- **Safe `set` option set (`SET_SAFE_LETTERS` / `SET_SAFE_NAMES`):** `-e`/`+e`, `-u`/`+u`, `-x`/`+x`, `-v`/`+v`, and `-o`/`+o` with `errexit`/`nounset`/`pipefail`/`xtrace`/`verbose` cannot redirect `cd`, enable `autocd`/`nullglob`, or move the cwd in `sh`, `bash`, or `zsh`; lone `-`/`+`, unquoted globs/braces/expansions before `--`, and other letters/names fail closed. (Only the post-`--` break is affected by Finding 3.)
- **No regressions outside M1-52:** Checked against [policy_rev4_properties.rs](crates/atrium-core/tests/policy_rev4_properties.rs) (property 2's globs, `=cmd`, `for`, `case`, `select`, `$(echo f)`), [policy_rev4_section10.rs](crates/atrium-core/tests/policy_rev4_section10.rs) (`nohup eval …`), [adversarial_fuzz_disk.rs](crates/atrium-core/tests/adversarial_fuzz_disk.rs), and `adversarial_policy.rs`'s `export CDPATH=/h/u; cd /tmp; cd .ssh; cat id_rsa` row (which keeps its best-effort HardDeny).
- **`m1_gate_bypasses.rs` round 4 tests:** Each new integration test asserts the contract's exact verdicts (`AskUnread` / `Allow` / `Allow` for Unread rows, `Hard("credential-read")` in every setting for kept rows, and non-Exhausted `AskUnread` / `Allow` / `Allow` for the two long-line budget rows).
