Saved by the orchestrator from `.orchestration/logs/M1-52-review13-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `4d52a4b6`. Before the review, the orchestrator's verification on a merge with `dev` (`c548ec9c`) passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1334 passed / 0 failed; policy suites as fast as `dev`. Scoped to the round 12 diff. Round 13 rework follows under D-120.

# M1-52 review, round 13 (Neon)

## Verdict

**request changes** (1 blocker, 2 majors).

Round 12 findings 1 and 3 are fixed. Round 12 finding 2's dual-keying and `lookup_argv` rework closes the ten wrapped-redirect rows tested in `r12_f2`, but leaves three real defects in scope:
1. Per-unit redirect matching via `lookup_argv` still drops P2's resolved write-redirect targets (`disk-wipe`) whenever P1's argv key diverges from `dev`'s `seg.argv` (leading assignments `X=1 ... > f`, subshell redirects `(echo hi) > f`, command substitutions `echo $(true) > f`) — all of which were `HardDeny` at `33aeef01` before round 11 removed `by_word` from redirects.
2. Dual-keying §4-wrapped units under both `full` and `argv` in `command_hooks` breaks `UnitHooks::at`'s per-occurrence count whenever a plain unit and a §4-wrapped unit share a stripped argv at the same depth, adding false `HardDeny` on fully modeled lines with known, correctly followed cwd.
3. Looking up §4-wrapped units by `seg.argv` sets `k0 = 0` with `WordHook::default()` for the stripped wrapper words, causing `word_hooks` to match wrapper words against `eff` operands and adding false `HardDeny` (`recursive-delete-outside-cwd`) on fully modeled lines.

---

## Findings

### 1. [Blocker] Round 12 finding 2's redirect fix still misses write redirects to devices when P1's argv key diverges from `dev`'s `seg.argv`

- **Location:**
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1084-L1134) (`command_hooks` stores redirect targets only in per-unit `UnitPaths::redirects` keyed by P1's argv)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2652-L2664), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3462-L3477) (`lookup_argv` matches only `seg.argv` or `eff`, and `is_device_in(..., false, m)` skips `by_word`)
- **Cause:**
  Round 11 finding 3 removed `by_word` from redirect checks so each unit reads only its own `UnitPaths::redirects`, and round 12 finding 2 patched `lookup_argv` / `command_hooks` for wrappers (`removed_wrappers` and `seg.argv != eff`). That leaves three remaining classes where P1 resolves `> f` to `/dev/sda`, puts it in `UnitPaths::redirects`, and `dev`'s `lookup_argv` still fails to find that P1 unit (all three were `HardDeny("disk-wipe")` at `33aeef01` before round 11):
  1. **Leading assignments:** P1 keeps `X=1` at the front of `u.argv` ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2324-L2332)), while `dev` puts `("X", "1")` in `seg.assignments` and omits it from `seg.argv` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1384-L1395), and likewise [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L274)). Neither `seg.argv` nor `eff` matches `["X=1", ...]`. (Note this also hits wrapped units with leading assignments: `X=1 command echo hi > f`, `X=1 exec > f`.)
  2. **Subshell redirect:** P1 drops `(` and `)` without flushing ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2229-L2256)), attaching `> f` to `Unit(0)` (`["echo", "hi"]`); `dev` flushes at `)` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L859-L875), [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L818)) and puts `> f` on a separate `Unit(1)` with `seg.argv = []`, `eff = []`, which misses `hooks.units["echo", "hi"]`.
  3. **Command substitution in argv:** P1 breaks words at `(` and `)`, giving `u.argv = ["echo", "$", "true"]`, while `dev` keeps `seg.argv = ["echo", "$(true)"]` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1127-L1145)).
- **Concrete lines & verdicts** (fixture: `proj/f -> /dev/sda`):
  - `X=1 command echo hi > f`
  - `X=1 echo hi > f`
  - `X=1 exec > f`
  - `X=1 > f`
  - `(echo hi) > f`
  - `echo $(true) > f`
  - **Verdict gotten:** `Ask` (Unread) in Home; **`Allow`** under an unscoped Any rule and under FullAccess.
  - **Verdict required (§1 step 2, D-204, D-207):** **`Deny` (`disk-wipe`)** in every setting (Home, prefix/Any rules, FullAccess).
- **Fix:**
  In `dev` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3463-L3477)), every write redirect to a device is unconditionally `disk-wipe` regardless of the command word, and P2's redirect `Target`s already carry their exact `t.access: AccessMode` (`Write` for `>`, `>>`, `2>`, `2>>`, `&>`, `&>>`; `Read` for `<`) and their per-unit (or D-206 last-known) resolved `canonical` path.
  Instead of routing write redirects through `UnitPaths::redirects` and `lookup_argv`, collect P2's resolved `TargetOrigin::Redirect` paths with `t.access == AccessMode::Write` (from both `targets` and `last_known_targets`) into a charged call-wide `BTreeSet<PathBuf>` on `Hooks` (e.g. `Hooks::write_redirect_paths`) and check `Self::any_device` on it once in `Ctx::check` (charging its length first). That:
  - catches all six lines above plus every wrapped form in `r12_f2`, independent of how P1 and `dev` split units or prefixes;
  - never leaks read redirects (`cat < f; cd sub && echo hi > f` and `command echo hi < f; cd sub && echo hi > f` stay Clear because `< f` has `AccessMode::Read`);
  - keeps `cat < f; cd sub && > f` HardDeny under D-206 (`> f` has `AccessMode::Write` and resolves to `/dev/sda` at the last known cwd);
  - eliminates `UnitPaths::redirects` altogether.
  (Optionally, for non-redirect operands behind leading assignments — e.g. `X=1 dd of=devlink`, `X=1 rm -rf victim/dir` — `lookup_argv` can also check `seg.assignments` prepended as `k=v` when `!x.seg.assignments.is_empty()`.)

---

### 2. [Major] Dual-keying §4-wrapped units in `command_hooks` breaks per-occurrence counts and adds false `HardDeny` on fully modeled lines

- **Location:**
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1271-L1318) (pushes every `!pre.is_empty()` unit into `hooks.units` under both `full` and `argv`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L376-L384), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2652-L2731) (`lookup_argv` counts wrapped units under `seg.argv` and plain units under `eff`, making `at_depth.len() != count`)
- **Cause:**
  When a line contains both a plain unit and a §4-wrapped unit with the same stripped argv at the same nesting depth, `command_hooks` inserts both units under `hooks.units[argv]` (`by_depth[depth].len() == 2`), while `dev`'s `lookup_argv` routes the wrapped unit to `hooks.units[full]` and counts only the plain unit under `hooks.units[argv]` (`total[(argv, depth)] == 1`). `UnitHooks::at` then sees `2 != 1`, returns `None`, and forces the plain unit onto `(&u.merged, &u.merged_paths)`. That leaks the wrapped unit's redirects (`merged_paths.redirects`), clears `quoted` when byte-level quoting differs ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L769-L771)), and ANDs `expanded` to `false` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L799)). All three witnesses below are 100% within §3/§4/§5/§6 with known, correctly followed cwd, were Clear on `edc33d1c`, and regressed to `HardDeny` on `4d52a4b6`:
- **Concrete lines & verdicts:**
  1. `command echo hi < f; cd sub && echo hi > f` (fixture: `proj/f -> /dev/sda`, `proj/sub/f` ordinary — `r11_f3`'s fixture; `command echo hi < f` is read-only so `cd sub` is followed to `proj/sub`, and `echo hi > f` writes ordinary `proj/sub/f`):
     - **Verdict gotten:** **`Deny` (`disk-wipe`)** in every setting (Home, Home + Any rule, FullAccess), because Unit 2 falls back to `merged_paths` and inherits Unit 0's `< f` (`/dev/sda`).
     - **Verdict required (§1, §2, §5):** Clear — `Ask` in Home (write redirect), **`Allow`** under an Any rule and under FullAccess.
  2. `cat ~/'.npmr*'; command cat ~/.npmr'*'` (ordinary `proj`, no symlinks, no `cd`; both units read literal `$HOME/.npmr*` with different quoting masks `[F,F,T,T,T,T,T,T]` vs `[F,F,F,F,F,F,F,T]`):
     - **Verdict gotten:** **`Deny` (`credential-read`)** in every setting, because Unit 0 falls back to `merged` where `quoted` was cleared, so `glob_reading` returns `None`, `globby` becomes `true`, and `glob_hit_folded("$HOME/.npmr*")` hits probe `$HOME/.npmrc`.
     - **Verdict required (§1, §2, §3):** Clear — `Ask` in Home (`command` wrapper disables `home_readonly_eligible`), **`Allow`** under an Any rule and under FullAccess.
  3. `cd dir/link && cat ../secret*; command cat '../secret*'` (fixture: `proj/dir/link -> proj/safe/sub`, `proj/safe/secret1` ordinary, `proj/dir/secret -> ~/.ssh/id_rsa` — `r11_f2`'s fixture):
     - **Verdict gotten:** **`Deny` (`credential-read`)** in every setting, because Unit 1 falls back to `merged` (`expanded = false`, `quoted = []`) and `dev` expands `proj/dir/secret*` on disk at its lexical cwd.
     - **Verdict required (§1, §2, §5):** Clear — `Ask` in Home, **`Allow`** under an Any rule and under FullAccess.
- **Fix:**
  In [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1274-L1318), key a unit with `!pre.is_empty()` **only** under `full` (moving `full_words` and `paths`, not inserting a second copy under `argv`). `dev`'s `lookup_argv` already looks up `seg.argv` (`full`) when `seg.argv != eff` and falls back to `eff` (which is also `full` if `dev` ever doesn't unwrap a §4 wrapper). This restores 1-to-1 per-occurrence counts on both `full` and `argv` and removes the duplicate deep clone of `words` and `paths`.

---

### 3. [Major] Setting `k0 = 0` with `WordHook::default()` on stripped wrapper words makes `word_hooks` match wrapper words against operands, adding false `HardDeny`

- **Location:**
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1291) (`vec![dev::WordHook::default(); n]` prepended for stripped wrapper words)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2717-L2720), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2800-L2820) (`k0 = 0` when `lookup_argv` returns `seg.argv`, so `word_hooks` scans `x.seg.argv[0..]`, including stripped wrapper words)
- **Cause:**
  Before round 12 (`edc33d1c`), `lookup_argv` returned `eff` for a §4-wrapped unit, so `k0 = seg.argv.len() - eff.len()` and `word_hooks` scanned only `x.seg.argv[k0..]` (`eff`). On `4d52a4b6`, `lookup_argv` returns `seg.argv` (`full`), setting `k0 = 0`, and `command_hooks` fills `full_words[0..n]` with `WordHook::default()` (`tilde_literal: false`, `quoted: vec![]`).
  When `delete_blocked` checks a target whose text equals a stripped wrapper word (e.g. `~/env`, whose basename folds to `env` in both P1's `fold_command_word` and `dev`'s `base`), `tilde_readings` calls `word_hooks(0, "~/env")`, matches `seg.argv[0]` with `tilde_literal == false`, sets `home = true`, and causes `target_paths` to resolve `"~/env"` to `$HOME/env` (outside `proj`), firing `recursive-delete-outside-cwd`.
  Notice this fires both when the wrapper word itself had a literal tilde (`''~/env rm -rf ''~/env`, lost by `WordHook::default()`) and when the wrapper word genuinely expands `~` while the `rm` operand is literal (`~/env rm -rf ''~/env`).
- **Concrete lines & verdicts** (ordinary `proj`, `proj/~/env` ordinary folder inside `proj`; both 100% modeled under §3/§4/§5/§6, cwd known and unchanged `proj`, Clear on `edc33d1c`):
  - `''~/env rm -rf ''~/env`
  - `~/env rm -rf ''~/env`
  - **Verdict gotten:** **`Deny` (`recursive-delete-outside-cwd`)** in every setting (Home, Home + Any rule, FullAccess).
  - **Verdict required (§1, §2, §3):** Clear — `Ask` in Home (`rm` is unknown), **`Allow`** under an Any rule and under FullAccess.
- **Fix:**
  1. In [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2800-L2820) (`Ctx::word_hooks`), skip stripped wrapper words before `eff`: when `x.seg.argv.ends_with(&x.eff)`, start scanning at `let start = k0.max(x.seg.argv.len() - x.eff.len());` and zip `x.seg.argv[start..]` with `ws[start - k0..]` (restoring pre-round-12 `word_hooks` scope over `eff` only, while keeping `k0 = 0` for `use_hook` and `eff_hook`).
  2. In [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1291), populate the prepended `full_words[0..n]` entries with each removed wrapper word's real `quoted` and `tilde_literal` (charged) instead of `WordHook::default()`, so `use_hook` on `Src::Argv(0)` ([words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L672-L680)) also sees the lexer's true provenance.

---

## Round 12 findings

1. **Finding 1 (`any_writes_device` skipped a glob's flag values behind a quoted twin):** **Fixed.** `any_writes_device` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3684-L3711)) now checks each position's `eff_hook(i, j)` `value_flag` via a separate charged `seen_device_hooks: HashSet<*const WordHook>`, matching `dd`'s pattern. `r12_f1_a_quoted_twin_doesnt_hide_a_globs_flag_value` covers all three `patch -z` lines.
2. **Finding 2 (wrapped redirects no longer reached `dev`):** **Not completely fixed.** The ten wrapped forms in `r12_f2_a_wrapped_units_redirect_is_its_own` now hit `disk-wipe`, but the fix leaves non-wrapper argv-key divergences open (**Finding 1** above: `X=1 command echo hi > f`, `X=1 echo hi > f`, `X=1 exec > f`, `X=1 > f`, `(echo hi) > f`, `echo $(true) > f`) and introduces two false-`HardDeny` regressions on fully modeled lines (**Findings 2 and 3** above).
3. **Finding 3 (`literal_kv` values counted as P2-recorded; earlier unrecorded word hid a later recorded one):** **Fixed.** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1227-L1247) now skips `k = 0`, counts only `h.expanded || !h.canonical.is_empty() || !h.matches.is_empty()` as `p2_recorded`, and inserts only recorded words into `first`.

---

## Checked and fine

- **Units `dev` unwraps that P1 doesn't (`command -p`, `env -u`, `env X=1`, `nohup`, `nice -10`, `time -p`, `command -Z X eval ...`, etc.):**
  - Every such wrapper leaves `p1_unread == true` (either `UnsupportedWrapperForm`, `MaxWrapReached`, or `ReservedWordOrConstruct`) and gets default `OperandRole::Path` (`non_path = false`) from P3 ([tools.rs](crates/atrium-core/src/policy/v4/tools.rs#L444-L537)), so P1's hooks never set `non_path = true` on them.
  - Because `p1_unread == true`, P2 follows no `cd` in such lines; after any `cd`, P2 resolves only at `last_known` (`at_last_known == true`), which leaves `h.expanded = false` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1149)) so `dev` still runs `Hooks::expand` at its own cwd (e.g. `cd sub && command -p cat a*`).
  - Double- and single-quoted `"~/.ssh/id_rsa"` keeps `tilde_literal = false` ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1221-L1262)), so `nohup cat "~/.ssh/id_rsa"` stays `HardDeny`.
  - Wrapped `dd`, `patch`, `rm`, and `find` behind non-§4 wrappers (`nohup dd of=devlink`, `command -p dd of*`, `nohup patch -z '--output*' --output* a.patch`, `nohup rm -rf victim/dir`, `nohup find vic*/dir -exec rm -rf {} +`) now receive P2's `value_of`, `value_flag`, `canonical`, and `matches` cleanly via `seg.argv`.
- **Two rows flagged for judgement in [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L3013) and [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L3049-L3052):**
  - `echo hi; command -p echo hi > out.txt`: expecting `b3_unread_rows` (`AskUnread` in Home / Home + `cd` rule, `Allow` under Any rule and FullAccess) is contract-exact under §2 and §4 (`command -p` is an unsupported wrapper form) and verifies no `HardDeny` leak.
  - `env cd other && cat -* -- -* -*`: pinning `Allow` under Any rule and FullAccess (not Home, since `-*` in option position is an unknown flag) is sound. (As a minor test note, `dev/words.rs:692-718` emits no `Use` for a 2-character `-*` word, so the `r12_f3` code fix is actually exercised by `cat of=a* of=a*` and verified by code inspection.)
- **§8 budget accounting in `git diff edc33d1c..HEAD`:**
  - `any_writes_device` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3693-L3707)) charges compute and both hash sets' allocation before insertion, and charges `h.value_flag.len() + 1` before `any_device`.
  - `lookup_argv` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2656)) charges `2 * strings_bytes(&x.seg.argv)` before comparing with `eff` and hashing `seg.argv`.
  - `command_hooks` wrapper extraction ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1029-L1045)) and repeat detection ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1228-L1234)) charge before allocating and scanning. No new §8 gap.

