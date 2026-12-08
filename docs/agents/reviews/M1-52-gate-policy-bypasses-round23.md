Saved by the orchestrator from `.orchestration/logs/M1-52-review23-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`, 1153 s), on `agent/opus/M1-52-gate-policy-bypasses` @ `f8ec23b` (round 23, D-217 sweep: `7e30a42`, `f8ec23b`). Orchestrator verification on a merge with `dev` (`c96f0b6`, with M1-56; cargo 1.99.1): all green, `cargo test --workspace` 1387 passed, 0 failed.

# M1-52 review, round 23 (Neon)

## Verdict

**request changes**

Round 23 fixes both round 22 blockers (`tilde_readings` now preserves `self.marked`, write redirects use `Ctx::redirect_target` instead of borrowing argv's `home = false`, and `check()`'s `WordGlob::Mixed` branch maps the literal-tilde half of `u.paths` back to `cands[n - cands.len()]` with `./` while letting `dev`'s glob expansion run alongside P2's on non-full calls), folds in the M1-56 `build_protected_set` step ordering cleanly with a contract-justified update to `p2_tests::round4_f3`, and introduces no new false HardDeny on calls read in full. However, auditing the D-217 sweep and the new `real_cwds` / `real_cwd_hits` machinery finds 4 Majors where `dev` still drops P2 hits, symlinked cwds, `$PWD`/`~±` resolutions, or symlinked `~/.ssh` glob matches on calls not read in full — sending `disk-wipe`, `recursive-delete-outside-cwd`, and `credential-read` lines to Allow under Home + Any and FullAccess — plus 1 Minor for §8 uncharged/under-charged allocations, duplicate `real_cwds` entries, and ~28K compute / ~12 KiB allocation overhead added to `r10_f3`.

## Findings

### 1. Major — `target_paths_of`'s `in_unit` still suppresses `Hooks::by_word` on calls not read in full when `f.hooks.is_some()` and the word has no `~` (sweep entry 5 incomplete)

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3356-L3383) (`target_paths_of`: `in_unit` still skips `self.facts.hooks.by_word.get(word)` whenever `self.units.get(i)` has `hooks.is_some()` and `!word.contains('~')`, even when `self.literal() == true`)
  - [M1-52-gate-policy-bypasses.md](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/docs/agents/handoffs/M1-52-gate-policy-bypasses.md#L2371) (sweep entry 5 claims the skip only needed `f.hooks.is_some()`)
- **Cause:**
  `target_paths_of` relies on the comment at [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3359-L3360) that a word with no `~` "has one reading wherever it is, so the lookup there could add nothing". That is false for any relative path (`devlink`, `victim/dir`) when P2's cwd diverged from the shell's cwd across a `cd` P2 does not follow: on `ls devlink; cd sub && cd .. && shred devlink`, P1 reads the line in full (`f.exact == true`, `f.hooks.is_some() == true`), P2 resolves `devlink` at `proj` (`/dev/sda`, stored in `hooks.by_word["devlink"]`), follows `cd sub` to `proj/sub`, then refuses `cd ..` (`Unread(UnknownCwd)`, setting `hooks.read_in_full = false` and `last_known_cwd = proj/sub`). P2 therefore resolves `shred`'s `devlink` only at `proj/sub` (`proj/sub/devlink`), `dev`'s own `unit_cwd` is `Known([proj])` (`real_cwds` skips `proj == a.start`), and `in_unit == true` suppresses `hooks.by_word["devlink"]` (`/dev/sda`) solely because `"devlink"` contains no `~` and `f.hooks.is_some()`. This directly violates D-217 (every place that removes a P2 hit must be removed or gated on D-213's `read_in_full`).
- **Concrete lines, settings, and verdicts:**
  - World: `r10_world()` (`cwd = $HOME/proj`, `proj/devlink -> /dev/sda`, `proj/victim -> $HOME/outside`, `$HOME/outside/dir` exists, `proj/sub` is an ordinary folder; real shell runs the final command in `proj`):
    - `ls devlink; cd sub && cd .. && shred devlink` (and `wipefs devlink`, `blkdiscard devlink`, `cp a.txt devlink`, `tee devlink`)
    - `ls devlink; cd sub && cd - && shred devlink`
    - `ls devlink; cd sub; sh -c 'cd ..; shred devlink'`
    - `ls victim/dir; cd sub && cd .. && rm -rf victim/dir`
    - `ls victim/dir; cd sub && cd .. && find victim/dir -delete`
  - Controls (`ls devlink; cd sub && cd .. && patch --output=devlink a.patch`, where `Target::split` sets `by_word: literal`, and `ls ''~/devlink; cd sub && cd .. && shred ''~/devlink`, where `word.contains('~')` is true): **HardDeny `disk-wipe`** in every setting.
  - All lines above wipe `/dev/sda` or delete `$HOME/outside/dir` in `sh`, `bash`, and `zsh`, yet get: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
  - Contract / D-213 / D-217 require: **HardDeny `disk-wipe`** / **`recursive-delete-outside-cwd`** in every setting.
- **Fix:**
  Gate `in_unit` on `!self.literal()` (D-213) rather than `!(self.literal() && word.contains('~'))`:
  ```rust
  let in_unit = !call_wide
      || (!t.by_word
          && !self.literal()
          && self.units.get(i).is_some_and(|f| f.hooks.is_some())
          && self
              .a
              .units
              .get(i)
              .is_some_and(|x| x.seg.argv.iter().any(|w| w == word)));
  ```
  To preserve `r10_f3` budget headroom (which previously paid ~250K units only because `canonical.extend(c)` duplicated the identical `PathBuf` already pushed by `word_hooks`, running `out.push` and `delete_blocked_as`'s three `lower(...)` calls twice on all 120 copies), skip any `p` from `by_word.get(word)` already present in `canonical` (charged; e.g., check against `canonical` directly for small `canonical.len()` or via a charged `HashSet<&PathBuf>`).

### 2. Major — `P2Expand::matches` drops canonical paths containing `*`, `?`, or `[`, breaking `real_cwds` (and glob matches) on directories like `store[1]`

- **Where:**
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L1501-L1558) (`P2Expand::matches` line 1546: `if canonical.iter().any(|b| matches!(b, b'*' | b'?' | b'[')) { continue; }`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2669-L2687) (`real_cwds` resolves a fully escaped literal directory path via `x.matches(Path::new(&pat), m)`)
  - [glob.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/glob.rs#L482-L502) and [glob.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/glob.rs#L867-L934) (`expand_shell_glob` sets `t.spelled = Some(...)` on every real glob match and `t.spelled = None` on literal words and no-match fallbacks)
  - Missing from the handoff's D-217 sweep table ([M1-52-gate-policy-bypasses.md](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/docs/agents/handoffs/M1-52-gate-policy-bypasses.md#L2365-L2406)).
- **Cause:**
  `real_cwds` backslash-escapes all glob-special characters and calls `P2Expand::matches` so `!word.has_unquoted_glob()` takes `expand_shell_glob`'s literal path resolution branch (`glob.rs:482`). However, `P2Expand::matches` discards every `Target` whose resolved `canonical` bytes contain `*`, `?`, or `[` — a heuristic intended only to filter out unmatched literal glob fallbacks. Whenever a symlinked `cd` target resolves to a canonical directory whose path contains `[`, `*`, or `?` (such as `$HOME/store[1]`, matching contract §10 row 8), `P2Expand::matches` silently drops it and `real_cwds` returns empty for that unit. The same check also drops real glob matches whose canonical path lies under a `[`-bearing directory (e.g., an `~/.ssh`-linked directory under `$HOME/store[1]`).
- **Concrete lines, settings, and verdicts:**
  - World: `cwd = $HOME/proj`, `proj/link -> $HOME/store[1]` (outside `proj`), `$HOME/store[1]/x` exists, `$HOME/store[1]/~/proj/x -> x` (self-symlink), `$HOME/store[1]/id_rsa -> $HOME/.ssh/id_rsa`:
    - `$(true); cd link && rm -rf x`
    - `cd link && find x -exec rm -rf {} +`
    - `$(true); cd link && find . -delete`
    - `true && cd link && rm -rf '~'/proj/x`
    - `$(true); cd link && cat id_rs?`
  - Controls (same lines with `proj/link -> $HOME/outside`, tested in `r23_sweep_a_cd_through_a_link_reads_where_it_goes`): **HardDeny `recursive-delete-outside-cwd`** / **`credential-read`** in every setting.
  - With `store[1]`, all 5 lines get: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
  - Contract / D-207 / D-217 require: **HardDeny `recursive-delete-outside-cwd`** (first 4) and **`credential-read`** (5th) in every setting.
- **Fix:**
  In `P2Expand::matches` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L1541-L1548)), compute `let globbed = word.has_unquoted_glob();` once before the loop and replace line 1546's `canonical` byte scan with `if globbed && t.spelled.is_none() { continue; }`. That drops only literal no-match fallbacks while preserving all literal `real_cwds` resolutions and all real glob matches regardless of characters in `canonical`.

### 3. Major — `target_paths_of`, `real_cwd_hits`, and `delete_blocked_as` omit `words::depends_on_cwd`, dropping `$PWD`/`${PWD}`/`~+`/`~-` (and quoted `'$PWD'`) from `real_cwds`, `unit_paths.cwds`, and unknown-cwd delete checks

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3403-L3406) (`target_paths_of`: `relative` uses `expand_home(word, home, &self.a.start, m)` and tests `!Path::new(&e).is_absolute()`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4095-L4098) (`real_cwd_hits`: same `relative` test)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3534-L3546) (`delete_blocked_as`: line 3540 recognizes `words::depends_on_cwd(t)` for `fixed_cwd`, but line 3538 `relative = literal || home_relative` omits it before `if unknown && relative`)
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L324-L374) (`expand_home` expands `~+`, `~-`, `$PWD`, `${PWD}` against `cwd`, producing an absolute path; `depends_on_cwd` identifies those prefixes)
  - Missing from the handoff's D-217 sweep table.
- **Cause:**
  `words::expand_home` expands `$PWD`, `${PWD}`, `~+`, and `~-` using the passed `cwd` (`&self.a.start` or `self.facts.cwd`), which is absolute. Consequently, `!Path::new(&e).is_absolute()` is `false` for all of them — even though `lexical_resolve` expands them relative to each candidate directory `c`, and even though on a P1-full / P2-Unread call single-quoted `'$PWD'/…` is a literal relative path `./$PWD/…` in every shell (`dev` strips the quotes and `expand_home` turns it into an absolute path). All three sites therefore drop `real_cwds`, P2's `unit_paths(i).cwds`, and the `unknown && relative` delete guard.
- **Concrete lines, settings, and verdicts:**
  - **P1-full / P2-Unread with quoted `'$PWD'` (relative path `./$PWD/…` in `sh`, `bash`, `zsh`):**
    - `cwd == $HOME` (`$OLDPWD = /tmp`): `cd - && rm -rf '$PWD'/sub`, `cd - && rm -rf '${PWD}'/sub`
    - `cwd == $HOME/proj`, `proj/link -> $HOME/outside`, `$HOME/outside/$PWD/proj/x -> x` (self-symlink): `cd link && rm -rf '$PWD'/proj/x`
  - **P1-Unread with unquoted `$PWD` / `~+` / `~-`:**
    - `cwd == $HOME`: `cd - && rm -rf $PWD/sub`, `cd - && rm -rf ~+/sub`, `cd - && rm -rf ~-/sub`
    - `cwd == $HOME/proj`, `proj/link -> $HOME/outside`, `proj/sshl -> $HOME/.ssh`: `cd -P link && rm -rf $PWD/x`, `cd -P link && rm -rf ~+/x`, `cd -P sshl && cat $PWD/id_rsa`, `cd -P sshl && cat ~+/id_rsa`
  - All lines above get: Ask (Unread) in Home and under prefix rules; **Allow** under **Home + Any** and **FullAccess**.
  - Contract / D-207 / D-217 require: **HardDeny `recursive-delete-outside-cwd`** / **`credential-read`** in every setting.
- **Fix:**
  Include `|| words::depends_on_cwd(word)` (gated on `home_reading` / `!literal_tilde`) in the `relative` / `home_relative` predicates in `target_paths_of` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3403-L3406)), `real_cwd_hits` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4095-L4098)), and `delete_blocked_as` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3534-L3538)). Verified against `adversarial_gate.rs:757-758` (`cd proj && cat $PWD/.npmrc`): `proj` is an ordinary folder so `real_cwds` is empty, and `cat` does not call `target_paths_of` or `delete_blocked_as`, so this adds no false HardDeny.

### 4. Major — Round 23's glob-match loops in `check()` and `real_cwd_hits()` omit `is_ssh_dir`, missing globs that expand through a symlink directly to `~/.ssh`

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3792-L3797) (`check()` `for f in &found` loop calls only `self.s.hit(f, u.role, m)`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4130-L4138) (`real_cwd_hits()` `for f in &found` loop calls only `self.s.hit(f, u.role, m)`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1474-L1515) and [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1620-L1629) (`self.trees` uses `CRED_TREES`, which does not contain `.ssh`; `Sensitive::hit_folded` returns `None` for `.ssh` itself because line 1621 requires `!r.is_empty()`)
- **Cause:**
  Round 23 added `for f in &found { self.s.hit(f, u.role, m) }` next to `tree_match_hit(&found, …)` so symlinked glob matches catch credential files (sweep entries 4 and 6). However, `$HOME/.ssh` itself is checked neither by `tree_match_hit` (`CRED_TREES` omits `.ssh`) nor by `Sensitive::hit` (which only matches children under `.ssh`), relying instead on `is_ssh_dir` + `ssh_dir_hit`. When a glob expands through a symlink directly to `$HOME/.ssh` (e.g. `proj/link -> $HOME/.ssh`, the exact fixture of `r23_f2` and `r23_sweep_p2s_matches_dont_replace_devs_expansion`), `found` contains `[$HOME/.ssh]` and neither check fires.
- **Concrete lines, settings, and verdicts:**
  - World: `r20_world()` plus `proj/link -> $HOME/.ssh` (and `proj/outl -> $HOME/outside`, `$HOME/outside/sshl -> $HOME/.ssh`), `$HOME/.ssh/id_rsa` present:
    - `true && cd sub && rg secret ../link*`
    - `true && cd sub && rg secret ''~/../../link*`
    - `true && cd sub && rg secret '~'/../../link*`
    - `true && cd sub && cp -r ../link* /tmp`
    - `$(true); cd outl && rg secret ssh*`
  - Controls (`rg secret link*`, `true && cd sub && cat ../link/id_rs?`): **HardDeny `credential-read`** in every setting.
  - All 5 lines above read/copy `$HOME/.ssh`, yet get: Ask (Unread) in Home and under prefix rules (`["rg"]`, `["cp"]`, `["cd"]`); **Allow** under **Home + Any** and **FullAccess**.
  - Contract (§5 S8) / D-213 / D-217 require: **HardDeny `credential-read`** in every setting.
- **Fix:**
  In both `for f in &found` loops ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3793-L3796) and [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4134-L4137)), also check:
  ```rust
  if self.s.is_ssh_dir(f, m) && self.ssh_dir_hit(u, m) {
      hits.push("credential-read", m);
  }
  ```
  (Because `literal_tilde || self.literal()` is `false` and `real_cwd_hits` does not run on calls read in full, and `ssh_dir_hit` excludes `ls`/listers, this adds no false HardDeny on calls read in full.)

### 5. Minor — §8 uncharged/under-charged allocations, duplicate `real_cwds` entries, and `r10_f3` budget overhead in round 23's `real_cwds`, `real_cwd_hits`, and mixed-glob loop

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2647-L2701) (`real_cwds`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4077-L4149) (`real_cwd_hits`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3728-L3734) (`check()` mixed-glob branch)
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L36-L41) (`CwdState::candidates`)
- **Cause:**
  1. **Uncharged `c.candidates()` allocations:** `CwdState::candidates(&self) -> Vec<&PathBuf>` allocates a new `Vec` (up to `(MAX_SEEN + 2) * 8 = 528` bytes) with zero `spent_alloc` charge on every call. Round 23 adds calls in `real_cwds` (once per unit, up to 512 units ≈ 270 KiB uncharged), `real_cwd_hits` (once per use merely to read `.len()`), and `check()`'s mixed-glob branch (once per path `n`).
  2. **Under-charged `v.push(r.clone())` and `table.insert` in `real_cwds`, and uncharged `names` `Vec` in `real_cwd_hits`:**
     - `real_cwds` line 2692 charges only `r.as_os_str().len() + size_of::<PathBuf>()` (24 bytes) instead of `super::grow(&mut v, m)` (the first push allocates `4 * 24 = 96` bytes, then 192, 384, …); line 2683 charges `1 * (size_of + 16)` rather than `2 * slot` for `table.insert`.
     - `real_cwd_hits` lines 4101–4116 allocate `names: Vec<(PathBuf, Option<PathBuf>)>` (4 × 48 = 192 bytes on first push) while line 4107 charges only `2 * n + 2 * r.len()` (as little as 14 bytes for short `word`/`r`, with no charge for `size_of::<(PathBuf, Option<PathBuf>)>()`).
  3. **Uncharged empty loop in `real_cwd_hits`:** when `!relative && !(literal_tilde || own_literal)` (e.g., an absolute or home path in a unit with non-empty `real`), `for r in real` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4099-L4105)) iterates over all entries of `real` with zero `spent` charge.
  4. **Duplicate `real_cwds` entries and `r10_f3` budget regression:** `CwdState` keeps duplicate candidates ([words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L1096-L1098)), so `real_cwds` pushes up to `MAX_SEEN` (64) duplicate copies of the same resolved folder into `v`, repeating work up to 64× in `target_paths_of` and `real_cwd_hits`. In addition, on `r10_f3`'s 120-copy `sh -c` line (243 units, every one at `a.start`), `real_cwds` eagerly grows `out` across 243 empty `Vec`s and charges `~28K` compute units and `~12 KiB` alloc bytes more than `bf793ad` (reducing `r10_f3` headroom for zero benefit when no candidate differs from `a.start`).
- **Fix:**
  - Add a zero-allocation `CwdState::as_slice(&self) -> &[PathBuf]` in `words.rs` and use it in `real_cwds`, `real_cwd_hits`, and `check()`.
  - In `real_cwds`: return `vec![]` without allocating `out` unless at least one unit has a candidate `p != &a.start` that resolves differently (making `r10_f3`'s extra cost ~243 units and 0 alloc bytes); deduplicate `v` per unit (charged); call `super::grow(&mut v, m)` before `v.push(r.clone())`; charge `2 * (size_of::<(&PathBuf, Vec<PathBuf>)>() + 16)` before `table.insert`.
  - In `real_cwd_hits`: return early before `for r in real` when `!relative && !literal_tilde && !own_literal`, and remove the `names` `Vec` entirely by running the per-path checks inline inside `for lit in [false, true]`.

## Round 22 findings

- **Finding 1** (Blocker — `tilde_readings` skipped `self.marked` whenever `UnitFacts::exact` was true, and write redirects borrowed argv's `home = false`): **Fixed.** [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3205) now ORs `self.marked(i, word, m)` into `literal` before returning on `any && f.exact`, and [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3891-L3895) / [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4245-L4253) evaluate output redirects with `Ctx::redirect_target` (`tilde: Some((literal, true))`), never reading argv's `word_hooks`. All 1A and 1B concrete lines and controls pass in `r23_f1_the_exact_reading_keeps_devs_literal_tilde` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L4513-L4565)) (note: 1B's `find … -exec` row relies on `real_cwds`, which still drops `store[1]`-style target names per Finding 2 above), and the writer's 1C substitution (`echo ''~/{up}dev/fd/../sda > ~/{up}dev/fd/../sda` and `>>` in `r23_f1_a_redirect_reads_its_own_tilde`, [m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L4577-L4589)) cleanly triggers the exact same P1-full / P2-Unread (`ProcessDependentPath`) / empty-`write_redirect_paths` code path without tripping the compute budget before `FS_MAX_STATS`, failing on `bf793ad` and passing on `f8ec23b`.
- **Finding 2** (Blocker — `check()`'s `WordGlob::Mixed` branch indexed `candidates().get(n)` and omitted `./` on the literal-tilde half of `u.paths`): **Fixed.** [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3728-L3754) maps `n >= cands.len()` to `own_literal = true`, `k = n - cands.len()`, and resolves `./{pattern}` at `cands[k]` (charged first), and [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3777-L3798) runs `dev`'s own expansion (`x.matches` + `self.s.hit`) alongside P2's `expanded` matches on non-full calls. All 11 lines and both controls pass across every setting in `r23_f2_a_mixed_glob_reads_its_literal_tilde_where_it_is` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L4600-L4633)).

## Checked and fine

- **No new false HardDeny on calls read in full:** Verified every changed hunk in `bf793ad..f8ec23b` under `hooks.read_in_full == true`: `real_cwds` returns `vec![]` immediately, `f.marked` is `None` (`drop_marks`/`convert`), `own_literal` in `WordGlob::Mixed` is always `false` (`u.paths.len() == cands.len()`), `p2.is_none() || self.literal()` preserves P2-only glob matching (`r12_f3`, `r21_f4`, `r17_f4`, `r18_a_line_read_in_full_keeps_its_reading`), and `redirect_target` keeps `home = true` consistently with `echo x > ''~/…` since B1.
- **M1-56 fold-in (`build_protected_set`) and `p2_tests::round4_f3`:** Verified [sensitive.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/sensitive.rs#L3374-L3430): moving step 5 (`atrium_protected_paths`, `write_only: true`) after step 6 (`ASK_FILES`, `ASK_TREES`, `ASK_NAME_PREFIXES`, `write_only: false`) prevents a large daemon folder from exhausting `listing_caps` before missing stores are listed, writes to disjoint identity lists (`write_only` vs `store`), and leaves step 5 as the only `write_only: true` consumer of `folded_spellings`/`list_dir`. Dropping the `write_only` gap assertion in `round4_f3_cached_listing_failure_is_recorded_for_every_access_scope` ([p2_tests.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L4737-L4762)) is justified by `Collector::gap` ([sensitive.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/sensitive.rs#L2722-L2730)) and `gap_applies` ([sensitive.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/paths/sensitive.rs#L2494-L2511)), where the `!write_only` `AnyTarget` gap strictly covers writes as well as reads (hiding no security gap). `r23_d217_a_large_daemon_folder_leaves_the_credential_stores_read` ([m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L4728-L4769)) encodes the contract's verdicts and fails on `bf793ad`.
- **Remaining sweep entries (entries 7–29) and D-209 exact facts:** Verified `evaluate.rs`'s `read_in_full` (D-209) vs `hooks.read_in_full` (D-213), `classify_search` keeping conservative `Path`/`ReadWrite` on unknown flags ([tools.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/tools.rs#L1038)) so `non_path` is never set wrongly, `seen_uses` / `seen_redirects` / `seen_device` / `seen_of` dedupe keys, `WordHook::additive` / `merge` (including `same_as`), `unit_facts` `finds` stack, `cd ~±` forms in `words.rs`, and `dev/shell.rs` + `lex/best_effort.rs` tilde marking.
- **Tests verified:** Verified all 7 `r23_*` tests encode the contract's verdicts across `d206_hard_rows` / `Preset::Home` and that their non-control rows fail on `bf793ad` (with the sole incidental exception of 1A's `cd - && find '~'/sub -exec rm -rf {} +`, where `find -exec` already made `f.exact == false` on `bf793ad`; the other 8 1A rows and all 6 1B rows failed on `bf793ad`). Ran `cargo clean -p atrium-core` and `cargo test -p atrium-core` with `CARGO_TARGET_DIR=/home/rodrigo/.t` across `m1_gate_bypasses` (114/114 passed, including all 7 `r23_*` and `r10_f3`), `--lib m1_52_` (28/28), `--lib round4_f3` (1/1), `adversarial_gate` (25/25), `adversarial_ordinary` (16/16), `adversarial_policy` (19/19), and `adversarial_regression` (57/57); `git status` remains clean at `f8ec23b`.
