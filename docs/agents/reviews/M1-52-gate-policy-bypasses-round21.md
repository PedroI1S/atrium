Saved by the orchestrator from `.orchestration/logs/M1-52-review21-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`, 1351 s), on `agent/opus/M1-52-gate-policy-bypasses` @ `ce1f8a8` (round 21 under D-212: `dafeff5`, `e8229d6`, fix-up `6512754`, `ce1f8a8`; Opus writer on rodrigo's machine). Orchestrator verification on a merge with `dev` (`207ae8c`, cargo 1.99.1): all green except `dev`'s pre-existing Linux `protected_service_files` failure (1374 passed, 1 failed).

# M1-52 review, round 21 (Neon)

## Verdict

**request changes**

Round 21's D-212 simplification removes `TildeLit::Literal` and `own_tilde_map`, eliminates the `sed`/`ls -I` false HardDenys on fully-modeled lines, fixes brace-expanded split values and the `r20_f2`/`r20_f4` test rows, closes the `cd_effect` scan-charge nit, and restores `r10_f3` budget headroom to within a few hundred units of `623c946`. However, two blockers remain: (1) setting `hooks.read_in_full` from P1's `!p1_unread && !p1_exhausted` alone drops all of `dev`'s own literal-tilde readings even when P2 or P3 leaves the line Unread (e.g. `UnknownCwd` after `true && cd sub`, `pwd || cd ''~`, `cd ..`, `cd ../../..`, or `touch x; cd ''~`), regressing a broad family of `credential-read`, `recursive-delete-outside-cwd`, and `disk-wipe` lines from HardDeny on `623c946` (and `9442c837`) to Allow under Home + Any and FullAccess; and (2) `unit_facts`'s new `finds` stack never pops stale deeper entries when returning to a shallower `-exec` unit, so an earlier `-exec sh -c 'find .'` still hijacks a subsequent nested `find`'s `exec_find` (`match_paths` and `marked`), sending `recursive-delete-outside-cwd` and `disk-wipe` lines to Allow. One minor finding remains in `6512754`'s `in_unit` narrowing for non-`~` split values on derived units.

## Findings

### 1. Blocker — `hooks.read_in_full` checks only P1 (`!p1_unread && !p1_exhausted`), disabling all of `dev`'s literal-tilde readings on lines P2/P3 mark Unread (`UnknownCwd`) and regressing `true && cd …` / `cd ..` lines to Allow

- **Where:**
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L784-L800) (`hooks.read_in_full = read_in_full`, using P1's `!p1_unread && !p1_exhausted`)
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L1049) (`tilde_literal: w.has_literal_unquoted_tilde()`, which is `false` for `'~'/…` and `"~"/…` per [model.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/model.rs#L185-L189), and covers neither redirect targets nor split values nor `cd_effect`)
  - [mod.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L311) (`let literal = !hooks.read_in_full;`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L986-L1005) (`drop_marks` clearing all `Unit::tilde` marks and setting `WalkOpts::literal_tilde = false`)
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L759-L761), [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L838-L845) (`split_tilde` and `last_tilde` returning `None` when `!literal`)
- **Cause:**
  D-209's `!p1_unread && !p1_exhausted` tests only whether P1 lexed the line identically to `dev` (safe for `Hooks::by_origin`). Reusing that same flag for D-212 assumes that whenever P1 read the line in full, P1/P2's exact reading resolves every path on the line. That fails whenever P1 reads the line in full (`p1_unread == false, p1_exhausted == false`) but **P2** (or P3) marks the call Unread — specifically `UnknownCwd` on `true && cd sub`, `pwd || cd sub`, `cd ..`, `cd ../../..`, `cd -e sub`, `cd sub < /etc/hosts`, or `touch x; cd ''~`:
  1. P2 does not follow the `cd` and resolves later operands only at the last known cwd (`proj`), which misses targets reached from `proj/sub`, `proj/~`, `proj/~-`, `$HOME`, or `/tmp`.
  2. `dev`'s walk *does* follow the `cd`, but because `hooks.read_in_full == true`, `dev` drops every `Unit::tilde` mark (`drop_marks`), sets `WalkOpts::literal_tilde = false`, disables `split_tilde` and `last_tilde`, and sets `Target::split(i, false)`.
  3. P1's `WordHook::tilde_literal` only rescues whole argv words starting with an *unquoted* literal `~` (`''~/…`, [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3600-L3602)). It does **not** cover:
     - **split values** (`--files0-from=''~/…`, `of=''~/…`, `--output=''~/…`, `--file=''~/…`, `-f~/…`), where `h.whole == false` and `h.hook.tilde_literal == false`;
     - **quoted leading `~` argv words** (`'~'/…`, `'~/…'`, `"~/…"`), where `Word::has_literal_unquoted_tilde()` is `false`;
     - **redirect targets** (`> ''~/…`, `< ''~/…`, `> '~'/…`), which have no `WordHook` (`Src::Other` and `word_hooks` covers `seg.argv` only);
     - **`cd` into literal `~`/`~-`/`~+`** (`cd ''~`, `cd '~'`, `cd ''~-`, `cd ''~+`), where `cd_effect` reads only `Unit::tilde` (cleared by `drop_marks`).
  In short, replacing `$(true);` in `r19_f4`/`r20_f3`/`r20_f4` with P1-valid `true &&` (or `pwd ||`, `cd .. &&`, `cd -e … &&`) turns every one of those HardDeny lines into Allow under Home + Any and FullAccess.
- **Concrete lines, settings, and verdicts (all regressions from `623c946`, and the non-split / non-`~±` lines also regressions from `9442c837`, which returned HardDeny in every setting):**
  - World (`r20_world`, plus `$HOME/~/proj/x` for the `cd ..` rows, and `$HOME` at depth 3 such as `/tmp/.tmpXXXXXX/home` with `/tmp/~` for the `cd ../../..` rows):
    - **Split values after P2-unknown `cd`:**
      - `true && cd sub && wc --files0-from=''~/../../../.npmrc`
      - `true && cd sub && dd of=''~/../../../.ssh/authorized_keys`
      - `true && cd sub && patch --output=''~/../../../.ssh/authorized_keys a.patch`
      - `true && cd sub && grep --file=''~/../../../.ssh/id_rsa README.md`
      - `true && cd sub && grep -f~/<40×a/><40×../>../../../.npmrc README.md` (using `r21_deep("../../../.npmrc")`)
    - **Quoted leading `~` argv words after P2-unknown `cd`:**
      - `true && cd sub && cat '~'/../../../.ssh/id_rsa`
      - `true && cd sub && cat '~/../../../.ssh/id_rsa'`
      - `true && cd sub && cat "~/../../../.ssh/id_rsa"`
      - `true && cd sub && cat '~'/../../../.npmrc`
      - `cd .. && rm -rf '~'/proj/x` (deletes `$HOME/~/proj/x`, outside `$HOME/proj`, while home reading `$HOME/proj/x` and P2's `proj/~/proj/x` are both inside `$HOME/proj`)
      - `cd .. && find '~'/proj/x -delete`
    - **Redirect targets with literal `~` (even `''~`) after P2-unknown `cd`:**
      - `true && cd sub && echo x > ''~/../../../.ssh/authorized_keys`
      - `true && cd sub && cat < ''~/../../../.ssh/id_rsa`
      - `true && cd sub && cat < '~'/../../../.ssh/id_rsa`
    - **`cd` into literal `~` / `~-` / `~+` after P2-unknown `cd`:**
      - `true && cd ''~ && cat ../../.ssh/id_rsa`
      - `true && cd '~' && cat ../../.ssh/id_rsa`
      - `pwd || cd ''~; cat ../../.ssh/id_rsa`
      - `cd -e ''~ && cat ../../.ssh/id_rsa`
      - `touch x; cd ''~ && cat ../../.ssh/id_rsa`
      - `true && cd ''~- && cat ../../.ssh/id_rsa`
      - `true && cd ''~+ && cat ../../.npmrc`
    - **Disk-wipe after P2-unknown `cd`:**
      - `cd ../../.. && dd of=''~/../../dev/sda` (from `$HOME/proj` at depth 4: real shell reaches `/tmp/~/../../dev/sda` = `/dev/sda`, while home reading is `/tmp/dev/sda` and P2's last-known-cwd resolution is `$HOME/dev/sda`)
      - `cd ../../.. && echo x > ''~/../../dev/sda`
    - **Gets on `ce1f8a8`:** Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
    - **Contract / D-212 requires (and `623c946` gave):** **HardDeny** (`credential-read`, `recursive-delete-outside-cwd`, or `disk-wipe`) in every setting.
- **Fix:**
  Keep D-209's `origins` condition at `!p1_unread && !p1_exhausted`, and set `hooks.read_in_full` (D-212's flag) only when the **entire model** (P1, cwd override, P3, P2, and 3b) left no part Unread or Exhausted: charge `outcome.parts.len() + 1`, then set `hooks.read_in_full = read_in_full && !budget.is_exhausted() && !outcome.parts.iter().any(|p| matches!(p.outcome, PartOutcome::Unread(_) | PartOutcome::Exhausted(_)))`. Every line the model reads in full (`r21_f4`'s `sed` and `ls -I`, `b1_literal_tilde_ordinary_folder_is_clear`, `r18_a_line_read_in_full_keeps_its_reading`) has zero `Unread`/`Exhausted` parts and keeps `hooks.read_in_full == true` (zero new false HardDenys; even `touch x; rm -rf ''~/proj` still avoids false-blocking via D-209's `exact == true`), while every P2/P3-Unread line above runs `dev` with `literal == true` under D-212.

### 2. Blocker — `unit_facts`'s `finds` stack never pops stale deeper entries on returning to a shallower `-exec` unit, letting an earlier `-exec sh -c 'find .'` hijack a subsequent nested `find`'s `exec_find`

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2798-L2865) (`unit_facts`: `finds` stack only pops when `x.exec_roots.is_none() && first == Some("find")`)
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4882-L4945) (`find_exec_units` pushing nested `find`'s `-exec` units at `level + 1` with `exec_roots: Some(...)` after an earlier `-exec`'s payload pushed a `find` at `level + 1` with `exec_roots: None`)
- **Cause:**
  In `unit_facts` (`deny.rs:2848-2865`), deeper entries on `finds` are only popped inside the `else` branch (`x.exec_roots.is_none() && first.as_deref() == Some("find")`). When an outer `find` at `level = L` has an earlier `-exec sh -c 'find .' \;` followed by a nested `-exec find … -exec …`:
  1. Outer `find` (`level = L`, `exec_roots = None`) pushes `(L, outer_idx, Some(outer_paths))` onto `finds`.
  2. First `-exec sh -c 'find .'` (`level = L + 1`, `exec_roots = Some(...)`) runs, then its payload `find .` (`level = L + 2`, `exec_roots = None`) pushes `(L + 2, payload_idx, None)` onto `finds`.
  3. Second `-exec find …` (`level = L + 1`, `exec_roots = Some(...)`) enters the `if x.exec_roots.is_some()` branch and does **not** pop `(L + 2, payload_idx, None)`.
  4. The inner `find`'s own `-exec` unit (`rm -rf {} +` or `shred dev*`) is emitted by recursive `find_exec_units(..., level + 1)` at **`level = L + 2`**. Its lookup `finds.iter().rev().find(|f| f.0 <= L + 2)` then matches the stale payload `(L + 2, payload_idx, None)` instead of `(L, outer_idx, Some(outer_paths))`.
  Consequently, `exec_find` points to the stale `find .` payload (which has neither P2's `match_paths` for the outer command's globs nor the outer `find`'s `marked` literal-tilde set) and `exec_paths` is `None`.
- **Concrete lines, settings, and verdicts:**
  - World (`r20_f1_world` / `r10_world`): `proj/link -> $HOME/outside`, `$HOME/outside/dir` exists, `proj/devlink -> /dev/sda`; and `$HOME/~/proj/x` exists (outside `$HOME/proj`) for the `cd ..` row.
    - `find . -exec sh -c 'find .' \; -exec find lin*/dir -exec rm -rf {} + \;`
      - Control (`find . -exec find lin*/dir -exec rm -rf {} + \;`): **HardDeny `recursive-delete-outside-cwd`** in every setting (outer shell expands `lin*/dir` to `link/dir` = `$HOME/outside/dir`, P2 puts `$HOME/outside/dir` in unit 0's `matches`).
      - With `-exec sh -c 'find .' \;`: **Gets** Ask (Unread) in Home and under `["find"]` prefix rule; **Allow** under **Home + Any** and **FullAccess**.
    - `find . -exec sh -c 'find .' \; -exec find . -exec shred dev* \; \;`
      - Control (`find . -exec find . -exec shred dev* \; \;`): **HardDeny `disk-wipe`** in every setting (outer shell expands `dev*` to `devlink` → `/dev/sda`).
      - With `-exec sh -c 'find .' \;`: **Gets** Ask (Unread) in Home and under `["find"]` prefix rule; **Allow** under **Home + Any** and **FullAccess**.
    - `cd .. && eval "find . -exec sh -c 'find .' \; -exec find ~''/proj/x -exec rm -rf {} \; \;"`
      - Control (`cd .. && eval "find . -exec find ~''/proj/x -exec rm -rf {} \; \;"`): **HardDeny `recursive-delete-outside-cwd`** in every setting (`exec_find`'s `marked` set contains `"~/proj/x"`, so `exec_roots_blocked` resolves `$HOME/~/proj/x`, outside `$HOME/proj`).
      - With `-exec sh -c 'find .' \;`: **Gets** Ask (Unread) in Home and under `["cd"]`/`["eval"]` prefix rules; **Allow** under **Home + Any** and **FullAccess** (stale `find .` has `marked == None`, so only home reading `$HOME/proj/x` is checked).
    - **Contract / D-207 / D-212 requires:** **HardDeny `recursive-delete-outside-cwd`** (rows 1 and 3) / **HardDeny `disk-wipe`** (row 2) in every setting.
- **Fix:**
  Before the `if x.exec_roots.is_some()` branch in `unit_facts` (`deny.rs:2848`), pop any finished deeper `find` entries on every unit: `while finds.last().is_some_and(|f| f.0 > x.level) { finds.pop(); }` (already covered by the `spent(m, finds.len() + 1)` charge on line 2845). When unit 3 (`-exec find …`, `level = L + 1`) arrives, `(L + 2, payload_idx, None)` is popped immediately, leaving `(L, outer_idx, Some(outer_paths))` on top for the nested `find`'s `-exec` units.

### 3. Minor — `6512754` narrowed `in_unit`'s bypass to `word.contains('~')` while leaving `Target::split` with `by_word: false`, so a sibling argv word still suppresses `Hooks::by_word` on non-`~` split values of derived units

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2952-L2959) (`Target::split` leaves `by_word: false`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3270-L3285) (`in_unit` bypassed only when `self.literal() && word.contains('~')`)
- **Cause:**
  Commit `6512754` restricted the `in_unit` bypass to `self.literal() && word.contains('~')` to avoid duplicating `by_word` lookups on `r10_f3`'s 120 `rm -rf a…` units, stating *"A text with none has one reading wherever it is, so the lookup there could add nothing and is skipped"*. That holds only when `unit_facts[i].hooks` actually carries P2's paths for the unit. For a unit P1 never parsed (`eval`, `bash -lc`, `| sh`), `unit_facts[i].hooks` is `None`, so `word_hooks` yields nothing, yet a sibling argv word with the same text sets `in_unit = true` and suppresses `Hooks::by_word` — contrary to D-212 ("no lookup by text can remove a reading"). (This was already Allow before `623c946`, became HardDeny in `dafeff5`, and reverted to Allow in `6512754`.)
- **Concrete lines, settings, and verdicts:**
  - World: cwd = `$HOME/proj`, `proj/devlink -> /dev/sda`.
    - `ls devlink; eval "patch --output=devlink devlink"` (valid `patch --output=OUTFILE ORIGFILE`)
    - Control: `ls devlink; eval "patch --output=devlink a.patch"` → **HardDeny `disk-wipe`** in every setting (via `Hooks::by_word["devlink"]`).
    - With sibling `devlink`: **Gets** Ask (Unread) in Home and under `["ls"]`/`["eval"]` prefix rules; **Allow** under **Home + Any** and **FullAccess** (whereas `dafeff5` returned HardDeny `disk-wipe`).
- **Fix:**
  Set `by_word: literal` in `Target::split(i, literal)` (`deny.rs:2957`) — or bypass `in_unit` whenever `self.literal() && (word.contains('~') || self.units.get(i).is_none_or(|f| f.hooks.is_none()))`. Neither adds any work on `r10_f3` (whose 120 `rm -rf a…` units use `Target::word` and have `hooks.is_some()` from `by_eff`).

## Round 20 findings

- **Finding 1** (Blocker — `exec_roots_blocked` hijacked by earlier `-exec` payload `find ~""`, and `find lin*/dir -exec sh -c 'find .' \; -exec rm -rf {} +`): **Partially fixed.** All 5 concrete lines now HardDeny `recursive-delete-outside-cwd` in every setting (`r21_f1_a_find_run_by_an_exec_lends_no_roots` passes and fails on `623c946`), and removing `TildeLit::Literal` prevents any unit from dropping a home reading. However, the new `finds` stack never pops stale deeper entries when returning to a shallower `-exec` unit, leaving nested `find` behind `-exec sh -c 'find .'` open (Finding 2 above).
- **Finding 2** (Blocker — `Target::split` leaving `by_word: false` so `~''/devlink` suppressed `Hooks::by_word["~/devlink"]`, plus secondary `use_index` edge case): **Fixed** for all concrete lines (`r21_f2_a_split_value_keeps_p2s_paths_for_its_text` passes in every setting and fails on `623c946`) and the secondary `use_index` edge case (every marked word now keeps its home resolution in `Use::paths`). A minor non-`~` remnant from `6512754` is noted as Finding 3 above.
- **Finding 3** (Major — `split_tilde` ran before `brace_expand`, missing `--file={./README.md,~''/…}`, `of={a/b/c,~''}/…`, `-f{a/b/,~''/../../.}npmrc`): **Fixed.** `split_tilde` (`words.rs:759-761`) scans for any `~` (charged, gated on `literal`), short-flag clusters find `last_tilde` in one charged scan (`words.rs:838-860`), and `words_of` (`words.rs:634`) keeps the mark per `~`-prefixed branch after `brace_expand`. All 5 lines pass (`r21_f3_a_split_value_reads_its_tilde_after_brace_expansion` and `dev/tests.rs::m1_52_r21_split_braces_and_no_literal_reading_on_a_full_line`) and fail on `623c946`.
- **Finding 4** (Major — unconditional `split_tilde` causing false HardDenys on modeled `sed` safe scripts and `ls -I` short-flag clusters): **Fixed** (with the `hooks.read_in_full` over-broadness side effect tracked in Finding 1 above). All 4 `sed` lines and the `ls -I` line now match the contract's verdicts (`r21_f4_a_line_read_in_full_takes_no_literal_tilde_from_dev`, which fails on `623c946`; confirmed `sed` has `code_runner_no_pin: true` in [tools.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/tools.rs#L1972), so Ask under `["sed"]` prefix rule is the contract's §7 verdict).
- **Finding 5** (Minor — 9/12 `r20_f2` rows and 6/8 `r20_f4` rows accidentally passed on `9442c837`): **Fixed.** `r20_f2` (`m1_gate_bypasses.rs:3995-4036`) now uses 3-component `a/b/c` decoys, `true; /bin/…` inside payload strings, and two distinguishing `find -exec` rows (all 13 rows fail on `9442c837`); `r20_f4` (`m1_gate_bypasses.rs:4090-4127`) uses `r21_deep` (40×`a/` + 40×`../`) on `grep -f`, `true; /bin/…;` on the `eval` rows, and `s/x/y/w ~/../../.npmrc` on `sed` (all 5 reworked rows fail on `9442c837`, and the 3 kept `dd if=` rows are accurately documented).
- **Finding 6** (Nit, §8 — `cd_effect`'s `unreadable(a)` uncharged when `home_reading == false`): **Fixed.** [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L1011) charges `a.len().saturating_mul(3)` before `unreadable(a)` (exact for `has_unknown_var`'s two scans plus `contains(['*', '?', '['])`).

## Checked and fine

- **D-209 line rule and removal of `TildeLit::Literal` / `own_tilde_map`:** Verified [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L784-L796) and [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3108-L3137): `Hooks::by_origin` and `UnitFacts::exact` still populate only when `!p1_unread && !p1_exhausted`; `TildeLit::Literal` and `own_tilde_map` are completely gone, `resolutions` and `analyze_units` (`fixed_cwd`) never drop home paths, `cd_effect` keeps `Cd::Lost([./~±])` for marked `~±`, and `marked_texts` / `marked` can only add the literal reading.
- **No new false HardDeny on lines P1 reads in full:** Checked every changed path when `hooks.read_in_full == true` (`literal == false`): `analyze_line` clears all `Unit::tilde` marks via `drop_marks`, `convert` drops marks, `WalkOpts::literal_tilde` is `false`, `words_of`/`split_tilde`/`last_tilde` emit no marks, `Target::split(i, false)` and `exec_roots_blocked` add no literal reading, and `KeptAnalyses` keys separately on `literal` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1205-L1295)) so Unread/`Unknown` analyses cannot pollute full-line cached analyses.
- **§8 charging and `r10_f3` budget headroom:** Verified every new charge in `marked_texts` (`deny.rs:2679-2694`), `drop_marks` (`deny.rs:1000-1005`), `finds` stack (`deny.rs:2845-2862`), `marked` (`deny.rs:3136`), `in_unit` (`deny.rs:3249, 3279`), `split_tilde` (`words.rs:760`), `last_tilde` (`words.rs:838-845`), `cd_effect` (`words.rs:1011`), `convert` (`mod.rs:170-174`), and `KeptAnalyses` (`deny.rs:1244`). On `r10_f3`'s 120-copy line (which has no `~`), `6512754` avoids both the redundant `by_word` lookups and per-suffix cluster rescans, adding only ~485 compute units (~0.003% of the 16.7M budget) and 0 extra alloc bytes over `623c946`.
- **Tests verified:** Ran `cargo clean -p atrium-core` and `cargo test -p atrium-core` with `RUSTUP_TOOLCHAIN=1.99.1 CARGO_TARGET_DIR=/home/rodrigo/.t` on `m1_gate_bypasses` (104/104 passed, including all `r21_*` and reworked `r20_*` / `b1_*` tests), `--lib m1_52_r` (26/26 passed), `adversarial_gate` (25/25), `adversarial_ordinary`, `adversarial_policy` (19/19), and `adversarial_regression` (57/57); `git status` remains clean at `ce1f8a8`.
