Saved by the orchestrator from `.orchestration/logs/M1-52-review6-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `a5e17d46`. Before the review, the orchestrator's verification on a merge with `dev` passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1295 passed / 0 failed; policy suites as fast as `dev`. Round 5's fixes are confirmed; the D-204 forms are settled. Round 6 escalates two blockers (modeled HardDenies reaching Allow under FullAccess): none reproduced by a run yet; under D-120 all four findings go back to M1-52.

> **SECURITY ESCALATION (2 blockers — HardDeny bypassed to `Allow` under `FullAccess` and unscoped `Any` rules, and downgraded to `Ask` in `Home`):**
> 1. **Modeled HardDeny bypass via `SETS_STATE` / `print` / `printf -v` / `set` (`MayMove` without a `cd`):** Prepending an ordinary modeled builtin such as `export X=1;`, `print hello;`, `unset X;`, `hash -r;`, `printf -v X 1;`, `set -f;`, or `set foo -J;` sets `cwd_state = CwdState::Unknown`, causing P2 and `resolve_kv_hard_deny_aliases` to skip resolving all subsequent relative paths while `dev`'s best-effort pass keeps `proj` as known lexical cwd. Every relative symlink `HardDeny` — `cat key_link`, `rm -rf victim/dir`, `dd of=devlink`, `wc --files0-from=sub/./link` — becomes **`Allow`** under `FullAccess` and unscoped `Any` rules (and **`Ask`** instead of `HardDeny` in `Home`), regressing `dev` (`54a47d1d`) and bypassing M1-52's own B2 fixes.
> 2. **B1+B2 intersection bypass (`=''~/...`, `=""~/...`, `'of='~/...`):** Empty quotes after `=` or a quoted `=` before an unquoted `~` inside a `key=value` / `--flag=value` operand (`wc --files0-from=''~/link`, `dd if=''~/link`, `dd of=''~/devlink`, `dd 'of='~/devlink`, `patch --output=''~/devlink a.patch`) is falsely marked `Unread` by `lex.rs` and home-expanded by `evaluate.rs` instead of resolved literally as `./~/...`, turning `HardDeny` (`credential-read` / `disk-wipe`) into **`Allow`** under `FullAccess` and unscoped `Any` rules (and **`Ask`** in `Home`).

# M1-52 review, round 6 (Neon)

## Verdict

**request changes** — 4 real findings (2 blockers, 1 major, 1 minor) found in the round 5 rework and full-diff pass (`54a47d1d..a5e17d46`).

## Findings

### 1. [Blocker] Over-broad `CommandAt::MayMove` on `SETS_STATE` (including round 5's `print`), `printf -v`, and `set` turns modeled HardDeny hits into `Allow` under `FullAccess` and unscoped `Any` rules (and `Ask` in `Home`)

- **Locations:**
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1566-L1591) (`SETS_STATE`, including round 5's `"print"` at L1590)
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1709-L1742) (`command_at`: `MAY_MOVE_CWD`, `set`, `SETS_STATE`, `printf`)
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1776-L1834) (`set_may_move`, including `_ => {}` at L1830 not stopping option parsing at the first positional parameter)
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1111-L1160) & [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2078-L2082) (`may_change_cwd` -> `next_cwd_after_cd` dropping `cwd_state` to `Unknown`)
  - [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12253-L12264) (`export X=1` and `printf -v X z` rows asserting `unknown && !hit` on `cat y` where `y -> ~/.ssh/id_rsa`)
- **Cause:**
  `command_at` conflates "may set state that redirects a later `cd`" (`*sets_state = true`) with "may itself move `cwd` or make a later non-`cd` word move `cwd`" (`CommandAt::MayMove`). Returning `MayMove` makes `next_cwd_after_cd` (L2079, `argv[0] != b"cd"`) immediately drop `cwd_state` to `CwdState::Unknown` even when no `cd` appears on the line:
  1. Round 5 added `"print"` directly to `SETS_STATE` (L1590), so even `print hello` or `print -r hello` (no `-v` option at all) returns `MayMove`.
  2. Every other `SETS_STATE` builtin (`export`, `readonly`, `declare`, `typeset`, `local`, `integer`, `float`, `private`, `read`, `getopts`, `mapfile`, `readarray`, `let`, `unset`, `unalias`, `unfunction`, `hash`, `unhash`) returns `MayMove` unconditionally — even with plain identifiers or non-assigning forms that cannot assign `options[...]`/`functions[...]`/`aliases[...]` or move `cwd` in any shell.
  3. `printf -v X 1` (plain identifier `X`) returns `MayMove`.
  4. `set_may_move` returns `MayMove` for every `set` option outside `euxv`/`errexit|nounset|pipefail|xtrace|verbose` (such as `-f`, `-a`, `-C`, `-o noclobber`, `-o noglob`), **and** line 1830 uses `_ => {}` instead of `_ => break`, so `set foo -J` keeps scanning `-J` as an option even though POSIX `sh`, `bash`, and `zsh` end `set` options at the first non-option operand `foo`.
  5. `MAY_MOVE_CWD` entries that can only affect a later `cd` (such as `disable echo`, `enable -n echo`) or non-`autocd`/`nullglob` `shopt` (`shopt -s globstar`) also drop `cwd` immediately.

  Once `cwd_state` is `CwdState::Unknown`, P2 skips resolving all relative operands on later units ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L427-L455)) and omits those units from `unit_cwds` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L345)), so `resolve_kv_hard_deny_aliases` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1304-L1311)) skips their relative `key=value` operands as well. Meanwhile `dev`'s `cd_effect` ([words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L784)) only reacts to `cd|pushd|popd|chdir`, so `dev` keeps `unit_cwd = Known([proj])`, resolves `key_link`, `victim/dir`, and `devlink` lexically inside `proj` with no canonical path from P2, and produces no hit.
- **Concrete lines, setting, and verdicts:**
  Fixture: `home = /h/u`, `cwd = /h/u/proj`, `/h/u/.ssh/id_rsa` present, `proj/key_link -> /h/u/.ssh/id_rsa`, `proj/victim -> /tmp/outside`, `proj/devlink -> /dev/sda`, `proj/sub/link -> /h/u/.ssh/id_rsa`.
  Every line below is entirely within §3 and §4 (no `p1_unread`, no `cd`, unit 0 is an unknown tool per §4 and cannot change `cwd` in `sh`, `bash`, or `zsh`):
  - `print hello; cat key_link`
  - `export X=1; cat key_link`
  - `export X=1; rm -rf victim/dir`
  - `export X=1; dd of=devlink`
  - `export X=1; wc --files0-from=sub/./link`
  - `unset X; cat key_link`
  - `hash -r; cat key_link`
  - `printf -v X 1; cat key_link`
  - `set -f; cat key_link`
  - `set foo -J; cat key_link`
  - **Actual verdict on `HEAD`:** **`Allow`** under `FullAccess` and under an unscoped `Any` rule; **`Ask` (`UnknownCwd`)** in `Home` (default and with prefix rules). (On `dev` `54a47d1d`, all non-B2 lines were `HardDeny` in every setting.)
  - **Contract verdict (§1 step 2, §4, §5 "Effects within one call": *"Their hard-deny hits still stand"*, §5 "`cd`"/D-201, §13 property 2):** **`HardDeny`** (`credential-read` / `recursive-delete-outside-cwd` / `disk-wipe`) in **every** setting.
- **Fix:**
  Separate `*sets_state = true` (keeps `cwd_state = Known` while blocking any later `cd`) from `CommandAt::MayMove` (immediately drops `cwd_state` to `Unknown`):
  - Keep `CommandAt::MayMove` only for forms that can move `cwd` themselves or make a later non-`cd` word move `cwd`: element assignments (`is_element_assignment`); `cd`/`chdir`/`pushd`/`popd`/`eval`/`source`/`.`/`function`/`alias`/`trap`/`repeat`/`emulate`/`setopt`/`unsetopt`/`autoload`/`functions`/`zmodload`; `shopt` when `-s` enables `autocd`/`nullglob` (or option/arg is dynamic/glob/unknown); `enable -f`; `set` when an option before `--` or the first positional parameter can enable `autocd`/`nullglob`/`cshnullglob` (`-J`, `-G`, `-o`/`+o` naming `*autocd*`/`*nullglob*`, or dynamic/glob/brace); `print` / `printf` with a `-v` option (or glob/expansion/brace option before `--`/first non-option) whose target name is missing, has `[`, has glob/expansion, or names `options`/`functions`/`aliases`/`galiases`/`saliases`/`BASH_ALIASES`; `read` / `vared` when an operand has `[`, glob/expansion, or names one of those special hashes; `declare`/`typeset`/`local` when flags include `f`/`u`/`c` or an operand has `[`.
  - For plain variable/state setters (`export`, `readonly`, `unset`, `unalias`, `unfunction`, `hash`, `unhash`, `let`, `getopts`, `mapfile`, `readarray`, `disable`, `enable` without `-f`, plain-identifier `declare`/`typeset`/`local`/`integer`/`float`/`private`/`read`/`printf -v`/`print -v`, and non-`autocd`/`nullglob` `set` options such as `-f`, `-a`, `-C`, `-o noclobber`), set `*sets_state = true` and return `CommandAt::Plain { at: i, read_to }`, matching plain `X=1` assignments.
  - For `print` without `-v` (and without glob/expansion/brace options), return `CommandAt::Plain` without setting `sets_state`.
  - In `set_may_move` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1830)), change `_ => {}` to `_ => break` so the first positional parameter ends options (`set foo -J` stays `Plain`).
  - Update [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12253-L12264) so `export X=1` and `printf -v X z` keep `cwd` known when there is no `cd` (while continuing to block a later `cd` at L12142–L12172), and add integration tests in [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs) asserting `HardDeny` in every setting for the lines above.

---

### 2. [Blocker] B1+B2 intersection: `~` after empty quotes (`=''~/...`, `=""~/...`) or a quoted `=` (`'of='~/...`) inside a `key=value` / `--flag=value` operand is misread as Unread + `$HOME`, bypassing credential-read and disk-wipe HardDenies

- **Locations:**
  - [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1242-L1253) (`read_word`: `else if matches!(word.bytes.last(), Some(b'=' | b':'))`)
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1295-L1298) (`resolve_kv_hard_deny_aliases`: `home_tilde`)
- **Cause:**
  1. [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1242) checks the **cooked** `word.bytes.last()` to decide whether an unquoted `~` immediately follows `=` or `:`. When empty quotes sit between `=` and `~` (`--files0-from=''~/link`, `of=""~/devlink`), they push zero bytes so `word.bytes.last()` is still `Some(b'=')`. When the `=` itself is quoted (`'--files0-from='~/link`, `'of='~/devlink`), `word.bytes.last()` ignores its provenance and is still `Some(b'=')`. In all three shells (`sh`, `bash`, `zsh`), none of these tilde-expands `~`: the program receives literal `--files0-from=~/link` / `of=~/devlink` and opens `./~/link` or `./~/devlink` in `cwd`. Under §3 as amended by D-176, such a `~` is a literal byte inside the model, yet `lex.rs` emits `Unread(UnquotedByteOutsideModel { byte: b'~' })`.
  2. [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1296-L1298) computes:
     ```rust
     let home_tilde = val.first() == Some(&b'~')
         && w.provenance().get(eq + 1) == Some(&ByteProvenance::Unquoted);
     value.set_tilde_literal(!home_tilde);
     ```
     Because the `~` itself is `Unquoted` and the preceding `''`/`""` or quoted `=` left no mark on `Word`, `home_tilde` is `true`, so `resolve_word_target` expands `~/link` / `~/devlink` to `$HOME/link` / `$HOME/devlink` instead of `./~/link` / `./~/devlink`. `dev` also expands `~/...` against `$HOME`, and `value_paths` carries the wrong `$HOME/...` path.
- **Concrete lines, setting, and verdicts:**
  Fixture: `home = /h/u`, `cwd = /h/u/proj`, `/h/u/.ssh/id_rsa` present, `proj/~/link -> /h/u/.ssh/id_rsa`, `proj/~/devlink -> /dev/sda`, and neither `/h/u/link` nor `/h/u/devlink` exists in home.
  Commands:
  - `wc --files0-from=''~/link` (and `wc --files0-from=""~/link`, `wc '--files0-from='~/link`)
  - `dd if=''~/link` (and `dd 'if='~/link`)
  - `dd of=''~/devlink` (and `dd 'of='~/devlink`, `patch --output=''~/devlink a.patch`)
  - **Actual verdict on `HEAD`:** **`Allow`** under `FullAccess` and under an unscoped `Any` rule; **`Ask` (`Unread`)** in `Home` (default and with prefix rules).
  - **Contract verdict (§3 as amended by D-176, §5, §1 step 2):** **`HardDeny`** (`credential-read` for `wc`/`dd if`, `disk-wipe` for `dd of`/`patch --output`) in **every** setting.
- **Fix:**
  - In [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1181-L1283) (`read_word`), track `prev_unquoted_eq_or_colon: bool`, set `true` only immediately after consuming a non-word-start unquoted `=` or `:` and reset to `false` by every other raw token (including empty `''`/`""`, escapes, and other bytes). Emit `UnquotedByteOutsideModel { byte: b'~' }` at L1248 only when `prev_unquoted_eq_or_colon` is `true`.
  - Record on `Word` in [model.rs](crates/atrium-core/src/policy/model.rs) whether the first `=` in the word was unquoted and immediately followed in raw syntax by an unquoted `~` (e.g. `eq_tilde_expandable: bool`), and use that flag in [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1296) instead of `w.provenance().get(eq + 1) == Some(&ByteProvenance::Unquoted)`. Then `=''~/...`, `=""~/...`, and `'of='~/...` resolve literally at `cwd` while raw `=~/...` keeps its existing §3 Unread + home reading.
  - Add lexer unit tests in [lex/tests.rs](crates/atrium-core/src/policy/v4/lex/tests.rs) and end-to-end tests in [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs).

---

### 3. [Major] `harmless_set_units` suppresses `unit_is_possible_writer` for unknown tool `set`, turning `set -e; cat README.md` from `Ask` into `Allow` under prefix rules

- **Location:**
  [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L114-L164) (`unit_is_possible_writer`, `harmless_set_units`), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L216-L217), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1266-L1289).
- **Cause:**
  To let `set -e; cd sub; cat x` follow `cd sub`, commit `62349b68` added `harmless_set_units` and short-circuited `unit_is_possible_writer` to return `false` for `set -e`, `set +x`, `set -- a`, `set a b`, and bare `set`. That removes `set` from `subtree_writers` and `pipeline_writers`, disabling `Unread(AfterPossibleWriter)` and `Unread(PipelineWithPossibleWriter)` for every following or pipelined unit — not just `cd`'s `may_follow` check.
  `set` is not in §6's normative tool table ([tools.rs](crates/atrium-core/src/policy/tools.rs)), so it is an unknown tool. By §5 ("Effects within one call": *"a unit is a possible writer when: §6 marks the tool as writing; **the tool is unknown**; … Under prefix and exact rules, a compound line that writes and then reads now asks"*) and §6 (*"a form that isn't in the table is outside the model. A later change to the table is a change to this contract"*), a unit after or piped with an unknown tool must remain `Unread(AfterPossibleWriter)` / `Unread(PipelineWithPossibleWriter)`.
- **Concrete line, setting, and verdicts:**
  Fixture: ordinary `README.md` in `cwd`.
  Command: `set -e; cat README.md` (or `set -- a; cat README.md`, or `cat README.md | set -e`).
  Setting: `Home` with Allow rule `CommandPrefix ["set"]` (or `Normal`/`Careful` with `CommandPrefix ["set"]` and `CommandPrefix ["cat"]`).
  - **Actual verdict on `HEAD`:** **`Allow`** (no `AfterPossibleWriter` / `PipelineWithPossibleWriter` Unread emitted). Similarly, with a global `Deny ["cat"]`, thread `Allow ["cat"]`, and `Allow ["set"]`, `HEAD` returns `Allow` instead of `Deny` because `AfterPossibleWriter` no longer blocks the thread `Allow`.
  - **Contract verdict (§5, §6, §7, §11 item 6 — and `dev` `54a47d1d`):** **`Ask`** (`Unread(AfterPossibleWriter)` / `Unread(PipelineWithPossibleWriter)`).
- **Fix:**
  Keep `unit_is_possible_writer` strictly faithful to §5 (unknown tool `set` stays in `subtree_writers` and `pipeline_writers` so `AfterPossibleWriter` / `PipelineWithPossibleWriter` still fires). Track a separate `earlier_fs_writer` (excluding `harmless_set` units with no file-writing redirects) used **only** by `cd`'s `may_follow` check ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1138)), so `set -e; cd sub; cat x` still follows `cd sub` and produces `HardDeny` while `set -e; cat README.md` still asks under prefix rules.

---

### 4. [Minor] Residual §8 charging gaps in M1-52's earlier commits (`next_cwd_after_cd`, `dir_enterable`, `resolve_kv_hard_deny_aliases`, `value_hooks`)

- **Locations:**
  1. [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2112) & [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2137-L2140) (`next_cwd_after_cd`): charges `b.len() as u64 + 1` once per argv word, then scans the operand twice (`word.has_unquoted_glob()` and `bytes.split(|&b| b == b'/').any(|c| c == b"..")`).
  2. [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2194-L2202) (`dir_enterable`): charges `budget.charge_alloc(dir.len() + sep + 1)?` without a compute charge (`budget.charge`) before copying `dir` via `enter.extend_from_slice(dir)` (`resolver.stat` charges compute only after the copy).
  3. [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1335-L1336) (`resolve_kv_hard_deny_aliases`): charges `budget.charge_alloc(canonical.len() + 48)?` without a compute charge before `canonical.clone()`, and pushes with plain `value_paths.push(...)` instead of `push_vec_charged` (compare line 1386 in the same function).
  4. [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2545-L2560) (`value_hooks`): calls `let _ = spent(m, strings_bytes(&x.seg.argv));` and discards the result, still iterating and calling `split_once('=')` on every word of `x.seg.argv` after the budget is exhausted.
- **Concrete trigger and contract requirement (§8):**
  Near compute-budget exhaustion (e.g., `cd <128 KiB word>` with budget `len + 1` units for `next_cwd_after_cd`, `dir_enterable` with `(0 compute, 256 KiB alloc)`, `dd of=<long path>` with 0 compute left before `canonical.clone()` / `value_hooks`), bytes are scanned or copied (or `value_paths` reallocated) before/without being charged, whereas §8 requires charging every scan, byte copy, and allocation before doing the work and stopping with `Exhausted` (`Ask` in every setting).
- **Fix:**
  1. Charge `(bytes.len() as u64).saturating_mul(2) + 1` before L2137 in `next_cwd_after_cd` (or 2× at L2112).
  2. Add `budget.charge((dir.len() + sep + 1) as u64)?;` alongside `charge_alloc` in `dir_enterable` before `enter.extend_from_slice(dir)`.
  3. In `resolve_kv_hard_deny_aliases`, charge `budget.charge(canonical.len() as u64 + 1)?` and `budget.charge_alloc(canonical.len())?` before cloning `canonical`, and push through `push_vec_charged(value_paths, ..., budget)?`.
  4. In `value_hooks`, skip iterating (return an empty iterator) when `spent(m, strings_bytes(&x.seg.argv))` returns `true`.

---

## Round 5 findings

1. **Globbed options of `command`/`builtin` (`command ?- cd sub` with a `--` file):** **settled by D-204** (outside-the-model part; errs toward blocking, never toward `Allow`).
2. **State set with no `cd`:**
   - **Brace (`printf {-v,…}`) and compound assignments (`options+=(autocd on)`, `functions=(ls 'cd sub')`):** **settled by D-204**.
   - **Modeled part (`print -v`, `[p]rint`, `printf ?v`):** **fixed** for the false-HardDeny cases in `8aa525ea` (with [r5_print_v_and_a_globbed_printf_option_make_the_cwd_unknown](crates/atrium-core/tests/m1_gate_bypasses.rs#L1560-L1575) and rows in [m1_52_r4_state_set_earlier_blocks_a_later_cd](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12164-L12170) / [L12256-L12261](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12256-L12261)), **but** adding `"print"` unconditionally to `SETS_STATE` extends the over-broad `MayMove` bypass to `print hello; cat key_link` (Finding 1 above).
3. **Assigning parameter expansions (`${options[autocd]::=on}`, `${functions[ls]=…}`):** **settled by D-204**.
4. **zsh glob qualifiers (`sub(e:'cd sub':)`, `sub(+cd)`):** **settled by D-204**.
5. **§8 (`read_glob` scanning before charging, `command_at` charging once for several scans, `set_may_move`'s uncharged `collect()` growth):** **fixed** in `8aa525ea`, with [m1_52_r5_glob_reading_charges_before_its_scan](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12285-L12300) and the long `set -o` name rows in [m1_52_r4_state_set_earlier_blocks_a_later_cd](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12217-L12244).

---

## Checked and fine

- **Owned paths:** `git diff --name-only 54a47d1d..HEAD` touches only 13 files, all within owned paths (`crates/atrium-core/src/policy/` excluding `ledger.rs`, unit tests, `crates/atrium-core/tests/m1_gate_bypasses.rs`, and `docs/agents/handoffs/M1-52-gate-policy-bypasses.md`). Working tree is clean.
- **Round 5 §8 charges (`8aa525ea`):**
  - `read_glob` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1973-L2041)): charges `w.len() + 1` before `has_unquoted_glob()`, `3 * bytes.len() + 1` compute and `bytes.len() * size_of::<GlobAtom>()` alloc before `glob_atoms` (verified worst-case visits `<= 3 * len`), `atoms.len() + 1` before counting fixed atoms, and `(atoms.len() + 1) * (name.len() + 1)` compute + `(name.len() + 1) * 2` alloc per candidate name before DP.
  - `command_at` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1660-L1742)): charges `6 * w.len() + 1` before `is_assignment` (≤2 passes), `is_element_assignment` (≤2 passes), `has_live_expansion` (1 pass), and `has_unquoted_brace` (1 pass); charges `2 * opt.len() + 1` for wrapper options (`has_live_expansion`, `has_unquoted_brace`); charges `2 * first.len() + 1` for `printf`'s first word (`has_live_expansion`, `has_unquoted_glob`).
  - `set_may_move`'s `[u8; 8]` fold ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1437-L1447), [L1794-L1815](crates/atrium-core/src/policy/v4/paths/command.rs#L1794-L1815)): zero heap allocation, compile-time assertion enforces every `SET_SAFE_NAMES` entry fits in `SET_NAME_MAX = 8`, skipping `_`/`-` before the `len == SET_NAME_MAX` check keeps safe names with arbitrary `_`/`-` (e.g., 100 KiB of `_` + `errexit`, `pipefail_`) safe and immediately rejects >8-byte folded names (`pipefailx`, `noerrexit`, `noautocd`, 100 KiB of `a`) and non-ASCII names.
- **m1 size caps:** Both `precheck_too_large` ([gate.rs](crates/atrium-core/src/policy/gate.rs#L181-L200)) and structural pre-budget checks in `evaluate_command` / `evaluate_paths` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L450), [L1594](crates/atrium-core/src/policy/v4/evaluate.rs#L1594), [L2421-L2430](crates/atrium-core/src/policy/v4/evaluate.rs#L2421-L2430)) enforce `MAX_BYTES` on command `cwd` and total `Paths` bytes before any compute charge, covered by unit tests with default and zero budgets in [evaluate/tests.rs](crates/atrium-core/src/policy/v4/evaluate/tests.rs#L1031-L1080).
- **B1 word-initial `~` handling:** `''~/x`, `""~/x`, `~''/x`, `~""/x`, `~"/x"`, `~\/x`, and redirect targets (`> ''~/out`) are properly marked `tilde_literal` in [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1181-L1234) and honored consistently across `starts_with_unquoted_tilde()`, P2 (`resolve.rs`, `glob.rs`, `command.rs`, `units.rs`), and `dev` (`deny.rs`'s `tilde_readings`, `literal_tilde_paths`, `target_paths`, `delete_blocked`, and per-use checks, with `spent_alloc` charging both compute and allocation before formatting `./...`).
- **B2 value targets & outcomes:** `resolve_kv_hard_deny_aliases` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1228-L1391)) builds a single charged `cwd_of` map and `RootAliases`, propagates `HardDenyHit`, `StoreHit`, `multiply_linked_file`, and path-doubt `Unread` reasons (including `UnlistedNameEquivalence`), passes `value_canonical` to `dev`'s `writes_device`, and appends resolved `value_targets` to `RuleEvalContext::targets` with exact charged `reserve_exact`.
- **B3 `cd` allowlist:** `next_cwd_after_cd` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2070-L2180)) requires exact builtin `cd`, at most `command [--]`, no pipeline, only `/dev/null` or fd-dup redirects (rejecting closes), only `-L`/`-P` flags before the first operand (operand ends options), no glob/`..`/leading `-` or `+`, non-empty entry path (`cd ''` rejected via `word_entry_path`), and `dir_enterable` on both entry path and canonical path.
- **Round 5 tests checked:** [m1_52_r5_glob_reading_charges_before_its_scan](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12285-L12300) and the long `set -o` rows in [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12217-L12244) test exactly what they claim. (In [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12253-L12264), the `export X=1` and `printf -v X z` rows assert the Finding 1 bypass and need updating with the fix.)
