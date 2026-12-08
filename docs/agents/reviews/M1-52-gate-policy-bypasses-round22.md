Saved by the orchestrator from `.orchestration/logs/M1-52-review22-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`, 1490 s), on `agent/opus/M1-52-gate-policy-bypasses` @ `bf793ad` (round 22 under D-213/D-214: `046c12a`, `bf793ad`). Orchestrator verification on a merge with `dev` (`41d3ce5`, cargo 1.99.1): all green except the Linux `protected_service_files` failure since fixed by M1-56 (1377 passed, 1 failed).

# M1-52 review, round 22 (Neon)

## Verdict

**request changes**

Round 22 implements D-213 (`hooks.read_in_full` now requires P1 to read the line in full and no `Unread`/`Exhausted` part in `outcome.parts`), closes the stale-`find` stack hijack (round 21 finding 2), closes the non-`~` split-value `by_word` suppression (round 21 finding 3), adds clean `r22_*` regression tests that fail on `ce1f8a8`, preserves §8 charging, and keeps `r10_f3` budget headroom unchanged. However, keeping D-209's `UnitFacts::exact` active on lines P1 reads in full while D-213 sets `hooks.read_in_full = false` exposes two remaining blockers where `dev` still discards its own literal-tilde readings for quoted/escaped leading `~` (`'~'/…`, `'~/…'`, `"~/…"`, `\~/…`) — and in one case borrows argv's `home = false` onto a write redirect — sending `recursive-delete-outside-cwd`, `disk-wipe`, and `credential-read` lines to Allow under Home + Any and FullAccess.

## Findings

### 1. Blocker — `tilde_readings` skips `self.marked` whenever `UnitFacts::exact` is true (and lets an argv word drop `home` for a write redirect), sending quoted-tilde `rm`/`find` and redirect lines on P2/P3-Unread calls to Allow

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3121-L3138) (`tilde_readings` returns `(literal, home)` at line 3135 whenever `any && f.exact`, before checking `self.marked(i, word, m)`)
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L784-L810) (`Hooks::by_origin` / `f.exact` uses P1's `read_in_full`, while `hooks.read_in_full` is `false` on P2/P3-Unread calls)
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L1059) and [model.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/model.rs#L185-L189) (`WordHook::tilde_literal` is `w.has_literal_unquoted_tilde()`, which is `false` for `'~'/…`, `'~/…'`, `"~/…"`, and `\~/…` because `provenance[0] != ByteProvenance::Unquoted`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3766-L3768) (`check` calls `self.is_device_in(i, &r.target, false, m)` → `Target::word(i, false)` → `tilde_readings`, which queries `word_hooks` over argv words, not redirects)
- **Cause:**
  On any call P1 reads in full (`!p1_unread && !p1_exhausted`) that P2 or P3 leaves Unread (e.g. `UnknownCwd`, `UnresolvablePath`, `CodeRunnerInlineCode`, `WalkCapReached`), `f.exact` is `true` while `hooks.read_in_full` is `false` (`self.literal() == true`, so `f.marked` holds `dev`'s `Unit::tilde` marks):
  1. For any quoted or escaped leading-`~` word (`'~'/…`, `'~/…'`, `"~/…"`, `\~/…`), `word_hooks` matches the exact `WordHook` (`any = true`) with `h.tilde_literal == false`, so line 3135 returns `(false, true)` and ignores `self.marked(i, word, m)`:
     - In `delete_blocked_as` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3450-L3463)), `literal == false` and `home_relative == false` (`$HOME/…` is absolute), so `relative == false` and **`if unknown && relative` is skipped**. When `cwd == $HOME` (contract §10's `home = cwd = /h/u`), `lost_cands` contains only `$HOME`, so every `use_index` path (`$HOME/sub`, `$HOME/~/sub`) lies strictly inside `cwd`, and `cd -` / `popd` / `pushd` / `cd ''~-` before `rm -rf '~'/sub` reaches Allow.
     - In `target_paths_of` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3326-L3360)), `literal == false` and `relative == false` skip resolving `./~…` at P2's real `unit_paths(i).cwds` (D-207). Even with `cwd == $HOME/proj`, after `cd link` (`proj/link -> $HOME/outside`), if P2 cannot canonicalize the target (e.g. `$HOME/outside/~/proj/x -> x` is a self-symlink, hitting `MAX_HOPS` → `Unread(UnresolvablePath)` → no `WordHook::canonical`, while `rm -rf` unlinks the symlink outside `proj`), `dev` only checks lexical `$HOME/proj/link/~/proj/x` and home `$HOME/proj/x` (both inside `proj`) and reaches Allow.
  2. For a write redirect `> r.target` (`deny.rs:3767`), `is_device_in` calls `tilde_readings(i, &r.target, m)` over `word_hooks` (argv words). If an argv word is `''~/<up>dev/sda` (`h.tilde_literal == true`) on the same unit as an unquoted redirect `> ~/<up>dev/sda` and P2 does not populate `write_redirect_paths` (e.g. an earlier P1-full unit exhausted `FS_MAX_STATS` → `Unread(WalkCapReached)`), `tilde_readings` returns `(true, false)` and drops the redirect's home reading `/dev/sda`.
- **Concrete lines, settings, and verdicts:**
  - **1A (`cwd == $HOME`, contract §10 setup `home = cwd = /h/u`, real shell `$OLDPWD = /tmp`):**
    - `cd - && rm -rf '~'/sub`
    - `cd - && rm -rf '~/sub'`
    - `cd - && rm -rf "~/sub"`
    - `cd - && rm -rf \~/sub`
    - `cd - && find '~'/sub -delete`
    - `cd - && find '~'/sub -exec rm -rf {} +`
    - `popd && rm -rf '~'/sub`
    - `pushd sub && rm -rf '~'/sub`
    - `cd ''~- && rm -rf '~'/sub`
    - Controls (`cd - && rm -rf ''~/sub`, `cd - && rm -rf ./~/sub`, `popd && rm -rf ''~/sub`): **HardDeny `recursive-delete-outside-cwd`** in every setting.
    - Gets: Ask (Unread) in Home and under prefix rules (`["cd"]`, `["rm"]`, `["find"]`); **Allow** under **Home + Any** and **FullAccess**.
    - Contract / D-212 / D-213 require: **HardDeny `recursive-delete-outside-cwd`** in every setting.
  - **1B (`cwd == $HOME/proj`, `proj/link -> $HOME/outside`, `$HOME/outside/~/proj/x -> x` self-symlink):**
    - `cd link && rm -rf '~'/proj/x` (and `'~/proj/x'`, `"~/proj/x"`, `\~/proj/x`, `find '~'/proj/x -delete`, `find '~'/proj/x -exec rm -rf {} +`)
    - Controls (`cd link && rm -rf ''~/proj/x`, `cd link && rm -rf ./~/proj/x`): **HardDeny `recursive-delete-outside-cwd`** in every setting.
    - Gets: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
    - Contract / D-207 / D-212 / D-213 require: **HardDeny `recursive-delete-outside-cwd`** in every setting.
  - **1C (`cwd == $HOME/proj`, `<up>` = `../` × depth of `$HOME` so `$HOME/<up>dev/sda` = `/dev/sda` while `./~/<up>dev/sda` stops short; preceded by P1-full multi-component operands exhausting `FS_MAX_STATS = 16,384`):**
    - `<exhaust stats>; echo ''~/<up>dev/sda > ~/<up>dev/sda`
    - Control (`<exhaust stats>; echo x > ~/<up>dev/sda`): **HardDeny `disk-wipe`** in every setting.
    - Gets: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
    - Contract / D-212 / D-213 require: **HardDeny `disk-wipe`** in every setting.
- **Fix:**
  1. In `tilde_readings` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3134-L3136)), always include `self.marked(i, word, m)` in the returned `literal` bit:
     ```rust
     if any && self.units.get(i).is_some_and(|f| f.exact) {
         return (literal || self.marked(i, word, m), home);
     }
     ```
     On a call read in full, `f.marked` is `None` (no-op; `r17_f4`'s `"rm -rf ''~/dir; rm -rf ''~/dir '2'<in"` also keeps `home == false` under D-209). On any call P1 read in full that P2/P3 left Unread, quoted/escaped leading `~` words now get `(true, true)`.
  2. In `check` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3766-L3768)), evaluate write redirects with `self.is_device_as(Target { unit: i, call_wide: false, tilde: Some((self.marked(i, &r.target, m), true)), by_word: false }, &r.target, m)` so a redirect never borrows `home = false` from an argv word.

### 2. Blocker — `check()`'s `WordGlob::Mixed` branch indexes `candidates().get(n)` and omits `./` on the literal-tilde half of `u.paths`, sending quoted-tilde mixed-quoting globs after a P2-unknown `cd` to Allow

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3613-L3688) (`check` `a.uses` loop: `literal_tilde` only checks `h.whole && h.hook.tilde_literal`; `mixed.map` calls `c.candidates().get(n)` and branches only on `if literal_tilde`)
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L658-L680) (`resolutions` places home resolutions at `0..cands.len()` and literal `./~…` resolutions at `cands.len()..2 * cands.len()`)
- **Cause:**
  On a call P1 reads in full (`f.exact == true`, populating `h.hook.quoted`) that P2/P3 leaves Unread (`hooks.read_in_full == false`, `literal == true`), a quoted/escaped leading-`~` word (`'~'/…`, `"~"/…`, `\~/…`) — or any split value (`h.whole == false`) — has `literal_tilde == false` (`deny.rs:3613`) while `words::resolutions` produces `u.paths` of length `2 * cands.len()`: home resolutions in `0..cands.len()` and literal `./~…` resolutions in `cands.len()..2 * cands.len()`. When the word also contains an unquoted glob metacharacter and a quoted `glob_special` byte (`'-'`, `'*'`, `'?'`, etc., [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L375)), `self.reading(h, m)` returns `Some(WordGlob::Mixed(pattern))` where `pattern` still starts with `~`. In `for (n, p) in paths.iter().enumerate()`:
  - For `n < cands.len()` (home half), `literal_tilde == false` resolves `pattern` as `$HOME/…`.
  - For `n >= cands.len()` (literal `./~…` half), `c.candidates().get(n)` returns `None` (falling back to `self.a.start` instead of `cands[n - cands.len()]`) **and** `literal_tilde == false` resolves `pattern` as `$HOME/…` again instead of `./{pattern}`.
  Both `self.s.glob_hit(pat, …)` (`deny.rs:3664`) and `x.matches(pat, …)` (`deny.rs:3680`) therefore run only on the home-expanded `pat`, never checking `./{pattern}` at `cands[n - cands.len()]`.
- **Concrete lines, settings, and verdicts:**
  - World: `r20_world` (`cwd = $HOME/proj`, `proj/sub/~` exists, `$HOME/.npmrc` and `$HOME/.ssh/id_rsa` exist; plus `$HOME/~` for the `cd ..` rows as in `r22_f1`, and `proj/link -> $HOME/.ssh` for the last row):
    - `true && cd sub && cat '~'/../../../.npmr[c'-']`
    - `true && cd sub && cat '~'/../../../.npmr[c'*']`
    - `true && cd sub && cat '~'/../../../.ssh/id_rs[a'-']`
    - `true && cd sub && cat '~'/../../../.ssh/id_rs[a'*']`
    - `true && cd sub && cat \~/../../../.npmr[c'-']`
    - `true && cd sub && cat "~/../../../.npmr"[c'-']`
    - `pwd || cd sub; cat '~'/../../../.npmr[c'-']`
    - `touch x; cd sub && cat '~'/../../../.npmr[c'-']`
    - `cd .. && cat '~'/../.npmr[c'-']`
    - `cd .. && cat '~'/../.ssh/id_rs[a'-']`
    - `true && cd sub && cat '~'/../../link/id_rs[a'-']` (with `proj/link -> $HOME/.ssh`: `x.matches` miss)
    - Controls (`true && cd sub && cat ''~/../../../.npmr[c'-']` and `true && cd sub && cat '~'/../../../.npmr[c]`): **HardDeny `credential-read`** in every setting.
    - All 11 lines above read `$HOME/.npmrc` or `$HOME/.ssh/id_rsa` in `sh`, `bash`, and `zsh`, yet get: Ask (Unread) in Home and under prefix rules (`["cat"]`, `["pwd"]`, `["touch"]`, `["cd"]`); **Allow** under **Home + Any** and **FullAccess**.
    - Contract / D-212 / D-213 require: **HardDeny `credential-read`** in every setting.
- **Fix:**
  In `check()` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3629-L3661)), look up `let cands = self.a.unit_cwd.get(u.unit).map(CwdState::candidates).unwrap_or(&[]);` once before the loop, and inside `mixed.map` map the second half of `u.paths` back to `cands[n - cands.len()]` with `./`:
  ```rust
  let is_lit = !literal_tilde && !cands.is_empty() && n >= cands.len();
  let cwd = cands
      .get(if is_lit { n - cands.len() } else { n })
      .map(|c| (*c).clone())
      .unwrap_or_else(|| self.a.start.clone());
  if literal_tilde || is_lit {
      if spent_alloc(m, pattern.len() + 2) {
          PathBuf::from("/")
      } else {
          lexical_resolve(&format!("./{pattern}"), &cwd, self.home(), m)
      }
  } else {
      lexical_resolve(pattern, &cwd, self.home(), m)
  }
  ```
  On calls read in full, `u.paths.len() == cands.len()`, so `is_lit` is always `false` (no change on full calls); allocation remains charged before `format!("./{pattern}")`.

## Round 21 findings

- **Finding 1** (Blocker — `hooks.read_in_full` checked only P1, dropping `dev`'s literal-tilde readings on P2/P3-Unread lines): **Partially fixed.** [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L803-L810) now implements D-213 (`read_in_full` plus no `Unread`/`Exhausted` part in `outcome.parts`, charged first), and all 23 concrete lines from round 21 (plus 2 extra `cd ''~±` rows) now pass as HardDeny across every setting in `r22_f1_a_call_p2_leaves_unread_keeps_devs_literal_tilde` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L4311-L4417)). However, because `f.exact` stays true on P1-full / P2-Unread lines, `tilde_readings` and `check()`'s `WordGlob::Mixed` branch still ignore `dev`'s literal-tilde readings for quoted/escaped `~` (Findings 1 and 2 above).
- **Finding 2** (Blocker — `unit_facts`'s `finds` stack never popped stale deeper entries on returning to a shallower `-exec` unit): **Fixed.** [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2854-L2856) pops every entry with `f.0 > x.level` on every unit before the `exec_roots` branch (covered by the existing `spent(m, finds.len() + 1)` charge at line 2846). Verified across single, nested, `other_readings`, and `eval`-wrapped `find -exec` trees in [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1796-L1812) and [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4882-L4945); all 3 concrete lines and their 3 controls pass in `r22_f2_a_finished_exec_find_lends_no_facts` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L4429-L4468)).
- **Finding 3** (Minor — `Target::split` left `by_word: false` so a same-text sibling operand on a derived unit suppressed `Hooks::by_word` for non-`~` split values): **Fixed.** [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2965-L2972) sets `by_word: literal` in `Target::split(i, literal)`, so split values on any non-full call always read `Hooks::by_word` while calls read in full are unchanged. `r22_f3_a_split_value_reads_p2s_paths_next_to_a_twin` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L4478-L4490)) covers `--output=`, `-o=`, `dd of=`, and the control across all settings.

## Checked and fine

- **No new false HardDeny on calls read in full:** Verified every caller of `hooks.read_in_full` / `literal`: when P1, P2, P3, and stage 3b emit no `Unread`/`Exhausted` part, `hooks.read_in_full` is `true`, `drop_marks` clears all `Unit::tilde` marks, `convert` drops marks, `WalkOpts::literal_tilde` is `false`, `split_tilde`/`last_tilde` emit no marks, `Target::split(i, false)` keeps `tilde: Some((false, true))` and `by_word: false`, and `r21_f4_a_line_read_in_full_takes_no_literal_tilde_from_dev` (`sed` and `ls -I`) and `r17_f4` / `r18_a_line_read_in_full_keeps_its_reading` keep their exact verdicts.
- **§8 charging and `r10_f3` budget headroom:** Verified all three code changes in `ce1f8a8..bf793ad`:
  - `evaluate.rs:804` charges `outcome.parts.len() as u64 + 1` before scanning `outcome.parts`, with zero allocations, and short-circuits when `read_in_full == false` (so `r10_f3`'s 120-copy `sh -c` line adds 0 compute units and 0 allocation bytes over `ce1f8a8`).
  - `deny.rs:2854` pops `finds` under the existing `spent(m, finds.len() + 1)` charge at line 2846, with zero allocations.
  - `deny.rs:2970` (`by_word: literal`) goes through the existing `spent(m, word.len() + 1)` and `grow`/`spent_alloc` charges in `target_paths_of` (`deny.rs:3299-3315`) and adds 0 work on `r10_f3` (no split values).
- **Tests verified:** Verified every `r22_*` row encodes the contract's verdicts across `d206_hard_rows` (Home, Home + `cd`, Home + command prefix rules, Home + Any, FullAccess), checked that the `up` calculation in `r22_f1`'s disk-wipe rows (`m1_gate_bypasses.rs:4398-4415`) distinguishes literal vs. home vs. last-known-cwd resolution portably across temp-root depths, and confirmed all non-control rows fail on `ce1f8a8`. Ran `cargo clean -p atrium-core` and `cargo test -p atrium-core` with `RUSTUP_TOOLCHAIN=1.99.1 CARGO_TARGET_DIR=/home/rodrigo/.t` on `m1_gate_bypasses` (107/107 passed), `--lib m1_52_r` (26/26 passed), `adversarial_gate` (25/25), `adversarial_ordinary` (16/16), `adversarial_policy` (19/19), and `adversarial_regression` (57/57); `git status` remains clean at `bf793ad`.
