Saved by the orchestrator from `.orchestration/logs/M1-52-review16-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `96a9cd58` (rounds 15 and 16 since `56d5783a`). Before the review, the orchestrator's verification on a merge with `dev` (`08a38f27`) passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1343 passed / 0 failed; policy suites as fast as `dev`. Round 16 rework (`96a9cd58`) answered two blockers found by an orchestrator probe of `bedc8078` (nested `eval` / `| sh` units borrowing suppressing facts). Round 17 rework follows under D-120.

Orchestrator probe (not merged): making every P1 fact additive (no `quoted`, `tilde_literal`, `non_path`, `expanded` for any unit) fails 10 existing tests with false HardDenies on ordinary lines (`grep .npmrc README.md`, `cat '.npmr?'*`, `rm -rf ~''/proj`), so the subtractive facts stay and must reach only the unit they were made for.

> **SECURITY ESCALATION (Finding 1, Blocker):** Even after `96a9cd58` made `UnitHooks::merged` additive-only, `UnitHooks::at(level, k, count)` still grants subtractive facts (`quoted`, `tilde_literal`, `expanded`) on a count-only match (`by_depth[level].len() == count`), without proving the `dev` unit and P1 unit are the same command. Because P1 and `dev` disagree on here-doc delimiter quote removal (`<<"\a"`, `<<'a"b'`) and nested quotes inside double-quoted `${...}` (`"${x:-"..."}"`), an attacker can pair a decoy P1 unit at depth 0 or 1 (hidden from `dev`) with a live `eval` or `X=1` unit at the same level (absent from P1 under that argv), satisfying `at(level, 0, 1)` 1:1 and suppressing `credential-read` and `recursive-delete-outside-cwd` hard denies all the way to **Allow** under `FullAccess` and `Any` rules (and **Ask** in `Home`). Findings 2 and 3 are also blocker bypass regressions introduced by `56d5783a..HEAD` that reach **Allow** under `FullAccess` and `Any` rules on D-206/D-207 `disk-wipe` and `recursive-delete-outside-cwd` lines.

# M1-52 review, round 16 (Neon)

## Verdict

**request changes** — 3 blockers (including the security escalation above), 1 major (false `HardDeny` regression on a modeled line), and 1 minor (§8).

## Findings

### 1. Blocker (Security Escalation): `UnitHooks::at` pairs a `dev` unit with a different P1 unit at the same argv and level, leaking subtractive facts (`quoted`, `tilde_literal`, `expanded`) to live `eval` / `X=1` commands

- **Location:**
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L334-L342) (`UnitHooks::at`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2632-L2657) (`lookup_argv`, including line 2656 falling through to `hooks.units[&x.eff]` for wrapped units)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2726-L2739) (`unit_facts`)
  - Triggering parser divergences: [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1931-L1945) & [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1951-L1955) vs [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1558-L1630) (here-doc delimiter quote removal); [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L529-L535), [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1091-L1097) & [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1001-L1020) vs [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1001-L1063) (nested quotes in `"${x:-"..."}"`).
- **Cause:**
  `UnitHooks::at(level, k, count)` assumes that equal per-argv counts at `level` prove the `k`-th `dev` unit and the `k`-th P1 unit are the same command. They are not:
  1. **Decoy unit seen by P1 only:**
     - **POSIX here-doc delimiter (`sh`/`bash`/`zsh`):** P1 decodes `<<"\a"` as `\a` and `<<'a"b'` as `a"b` per POSIX, ending the here-doc on line 2 and parsing line 3 as a P1 unit at `depth = d`. Both `dev/shell.rs` and `lex/best_effort.rs` strip every `'`, `"`, and `\` from the delimiter (`<<"\a"` → `a`, `<<'a"b'` → `ab`), swallowing line 3 into `cat`'s `clearly_text` (`!feeds_code`) here-doc body and emitting 0 units for it.
     - **Double-quoted `${...}` with inner quotes (`bash`/`zsh`):** P1 does not track `${...}` inside `"..."`, closes `scan_double_quoted` at the inner `"`, and parses the middle command as a P1 unit at `depth = d`. Both `dev/shell.rs` and `lex/best_effort.rs` keep `"${x:-"..."}"` as a single argument to `echo` and emit 0 units for the middle command.
  2. **Live unit seen by `dev` only under that argv at the same `level`:**
     - At `level = 1`: `eval '…'` (or `echo '…' | sh`, `find . -exec … \;`) produces a `dev` unit at `level = 1` that P1 does not parse.
     - At `level = 0`: `X=1 CMD …` (or `"no\<newline>hup" CMD …` falling through `lookup_argv` line 2656) has `seg.argv = eff = CMD …` in `dev` (`X=1` moved to `seg.assignments`), while P1 keyed it under `["X=1", "CMD", …]` (or `["no\\\nhup", …]`).
  3. Because P1 has 1 entry at `depth = d` and `dev` has `count = 1` at `level = d`, `u.at(d, 0, 1)` returns `Some((words, paths))`, handing the decoy's `quoted`, `tilde_literal`, or `expanded` to the live command. Both `dev` passes (`analyze_line_kept` and `best_effort.units`) behave identically (`RawUnits::covers` skips pass 2; even uncovered, pass 2 hits the same `at(d, 0, 1)`).
- **Concrete command lines and verdicts:**
  1. **Level 1, `credential-read` via `quoted` (pure POSIX `sh`/`bash`/`zsh`, `$HOME/.npmrc` exists):**
     ```sh
     sh -c 'cat <<"\a"
     \a
     cat "~/.npmr?"
     a'; eval 'cat ~/.npmr?'
     ```
     - P1 parses `cat "~/.npmr?"` at `depth = 1` (`quoted = [true; 8]`; P2 resolves literal `./~/.npmr?`, no hit). `dev` emits only `eval`'s live `cat ~/.npmr?` at `level = 1`. `u.at(1, 0, 1)` gives `WordGlob::Literal`, suppressing `glob_hit` and `Hooks::expand`; `raw_hit` does not match `~/.npmr?`.
     - **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home` and `Home + cat` prefix rule.
     - **Contract requires (§1 step 2, §2, D-204):** **HardDeny** (`credential-read`) in every setting.
  2. **Level 1, single-line `credential-read` via `quoted` (`$HOME/.npmrc` exists):**
     ```sh
     sh -c 'echo "${x:-"; cat ~/.npmr\?; echo "}"'; eval 'cat ~/.npmr?'
     ```
     - P1 parses `cat ~/.npmr\?` at `depth = 1` (`quoted[7] = true` → `WordGlob::Literal`; P2 resolves literal `$HOME/.npmr?`, no hit). `dev` emits only `eval`'s live `cat ~/.npmr?` at `level = 1`.
     - **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home` and `Home + cat` rule.
     - **Contract requires (§1 step 2, §2, D-204):** **HardDeny** (`credential-read`) in every setting.
  3. **Level 1 & Level 0, `recursive-delete-outside-cwd` via `tilde_literal` (`$HOME/outside` exists outside `proj`):**
     - Level 1 single-line: `sh -c 'echo "${x:-"; rm -rf ~\/outside; echo "}"'; eval 'rm -rf ~/outside'`
     - Level 0 single-line: `echo "${x:-"; rm -rf ''~/outside; echo "}"; X=1 rm -rf ~/outside`
     - Level 0 pure POSIX heredoc:
       ```sh
       cat <<'a"b'
       a"b
       rm -rf ''~/outside
       ab
       X=1 rm -rf ~/outside
       ```
     - P1's decoy carries `tilde_literal = true`; `u.at(d, 0, 1)` gives `tilde_readings = (true, false)`, so `delete_blocked` checks only `<proj>/~/outside` (inside cwd).
     - **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home` and `Home + rm` rule.
     - **Contract requires (§1 step 2, §2, D-204):** **HardDeny** (`recursive-delete-outside-cwd`) in every setting.
  4. **Level 1, `credential-read` via `expanded` (`proj/sub/secret_link -> $HOME/.npmrc`, no `secret*` in `proj`):**
     ```sh
     sh -c 'cat <<"\a"
     \a
     cat secret*
     a'; eval 'cd sub && cat secret*'
     ```
     - `cat` is a known non-writer, so P2 expands `cat secret*` inside `sh -c` in `proj` (0 matches → `expanded = true, matches = []`). `u.at(1, 0, 1)` hands `expanded = true, matches = []` to `eval`'s `cat secret*` (at `proj/sub`), causing [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3394-L3396) to skip `Hooks::expand` and check empty `matches`.
     - **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home` and `Home + cat` rule.
     - **Contract requires (§1 step 2, §2, D-204):** **HardDeny** (`credential-read`) in every setting.
- **Fix:**
  Replace count-based 1:1 matching with **proven source-span identity**:
  1. Record the byte offset of each unit's first argv word (before wrapper removal) in its text, plus the ancestor chain of parent `-c` shell offsets (`origin: Option<[u32; MAX_DEPTH + 1]>`, fixed-size `Copy`, zero heap allocation) in P1 (`CommandUnit` is `pub(crate)`), `dev/shell.rs`, and `lex/best_effort.rs` (needed so modeled pipelines in pass 2 keep their 1:1 match).
  2. Set `origin = None` on every `dev` / `best_effort` unit that did **not** come from top-level lexing or a modeled `-c` script (`eval`, `| sh`, `find -exec`, `$(...)`, here-doc/here-string bodies, `env -S`, `other_readings`, `ambiguous_tail`, `crontab`), and require `x.seg.assignments.is_empty()`, `x.exec_roots.is_none()`, and a direct `hooks.units` match on `x.seg.argv` (not `wrapped_by_eff` and not the `x.seg.argv != x.eff` fallthrough to `hooks.units[&x.eff]` at [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2656)).
  3. Match `UnitHooks::at` on exact `(depth, origin)`. Two distinct commands in the same text cannot share a starting byte offset, so a decoy P1 unit can never lend subtractive facts to a different `dev` unit, while genuine 1:1 units (including `rm -rf ~''/proj` and `cat '~/.npmr?'`) continue to match.

### 2. Blocker: Dropping `UnitPaths::cwds` from `wrapped_by_eff` (`bedc8078`) and removing `UnitHooks::merged_paths` (`96a9cd58`) regresses D-206/D-207 `recursive-delete-outside-cwd` hard denies to Allow

- **Location:**
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1355) (`bedc8078` passes `dev::UnitPaths::default()` into `wrapped_by_eff`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L256-L264), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L302-L328), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2735-L2748) (`96a9cd58` removes `merged_paths` and `UnitPaths::merge`, returning `paths: None` on fallback and passing `last_find = None` to `find -exec` units)
- **Cause:**
  `find -delete` and `find -exec rm -rf {} +` have an implicit `.` root that is not an operand in `argv`, so P2's resolved real cwd (`$HOME/outside`) or D-206 last-known cwd (`<proj>`) reaches `delete_blocked` **only** via `UnitPaths::cwds` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3101)). Meanwhile `dev` follows `cd link_outside &&` lexically to `<proj>/link_outside` (strictly inside `<proj>`), and pass 2 (`best_effort.units`) runs with `fixed_cwd = true`, which skips relative `.`. Dropping `cwds` from `wrapped_by_eff` (`bedc8078`) and deleting `merged_paths` (`96a9cd58`) therefore drops the hard deny on every fallback `find -delete` / `find -exec rm -rf {} +` unit.
- **Concrete command lines and verdicts (all were **HardDeny** `recursive-delete-outside-cwd` at `56d5783a`, all regressed in `56d5783a..HEAD`; setup: `$HOME/outside` exists outside `proj`, `proj/link_outside -> $HOME/outside`):**
  1. **`bedc8078` (`wrapped_by_eff` drops `cwds`, real `\n` after `\`):**
     ```sh
     cd link_outside && "/usr/\
     bin/env" find -delete
     ```
     (and `cd link_outside && "/usr/\<newline>bin/env" find -exec rm -rf {} +`)
     - P1 marks the double-quoted `\<newline>` Unread, unwraps `env`, sets `spelled_otherwise = true`. P2 makes cwd unknown after `cd link_outside` and records `last_known_cwd = <proj>` in `UnitPaths::cwds` (D-206). `bedc8078` drops `cwds` when copying into `wrapped_by_eff`. `dev` resolves `.` only at lexical `<proj>/link_outside`.
     - **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home`.
     - **Contract requires (D-206, D-207, §1 step 2, §2):** **HardDeny** (`recursive-delete-outside-cwd`) in every setting.
  2. **`96a9cd58` (`merged_paths` removed — 100% modeled syntax, P2 knows real cwd `$HOME/outside`):**
     ```sh
     cd link_outside && find -delete && find -delete '2'>/dev/null
     ```
     - Every unit is within §3 and §4 (`p1_unread == false`). P2 follows `cd link_outside` to `$HOME/outside` and records `cwds = {$HOME/outside}` on Unit 1 (`find -delete`). In `dev`, [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1288-L1296) eats `'2'` on Unit 2 as `fd = 2`, producing 2 `["find", "-delete"]` units at `level = 0` vs P1's 1. `u.at(0, k, 2)` returns `None`; without `merged_paths`, `paths` is `None`, and `dev` checks only `<proj>/link_outside`.
     - **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** in `Home`.
     - **Contract requires (D-207, §1 step 2, §2):** **HardDeny** (`recursive-delete-outside-cwd`) in every setting.
  3. **`96a9cd58` (`merged_paths` removed — D-206 last-known cwd `<proj>`):**
     ```sh
     cd link_outside && find -delete && X=1 find -delete
     ```
     (and `cd link_outside && find -exec rm -rf {} + && X=1 find -exec rm -rf {} +`)
     - `dev` strips `X=1` into `seg.assignments`, giving 2 `["find", "-delete"]` units at `level = 0` vs P1's 1; `u.at(0, k, 2)` returns `None`, dropping `cwds = {<proj>}` (and setting `last_find = None` for `-exec`).
     - **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home`.
     - **Contract requires (D-206, D-207, §1 step 2, §2):** **HardDeny** (`recursive-delete-outside-cwd`) in every setting.
- **Fix:**
  `UnitPaths::cwds` is purely additive (it can never remove a hard deny). Restore charged `paths.clone()` into `wrapped_by_eff` (which stays empty on every modeled line once gated) and restore `UnitPaths::merge` / `UnitHooks::merged_paths` for the fallback. To prevent fallback `cwds` from ever resolving an unrelated unit's redirect target in another folder (`'2'>sda` at `/dev`), restrict `target_paths_in`'s `unit_paths` lookup when `call_wide == false` (the redirect check at [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3489)) to 1:1-matched `paths` only—P2 already puts every P2-resolved write redirect (at both known and last-known cwds) into call-wide `Hooks::write_redirect_paths`.

### 3. Blocker: `spelled_otherwise` gate (`bedc8078`) only checks `DoubleQuoted` provenance, dropping all P2 facts for wrappers with unquoted `${...}` or `` `...` `` (`r14_f1`-class bypass to Allow)

- **Location:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1067-L1074)
- **Cause:**
  `spelled_otherwise` only checks `matches!(b, b'\\' | b'`' | b'$') && p == ByteProvenance::DoubleQuoted`. However, P1 and `dev` also spell **unquoted** `${...}` and `` `...` `` in a removed wrapper word differently:
  - On `/usr/bin/${x:-''}/env` (valid in POSIX `sh`, `bash`, and `zsh`; expands to `/usr/bin//env` == `/usr/bin/env` when `x` is unset) or ``/usr/bin/`''`/env``:
    - P1 ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1222-L1229), [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1490-L1503)) strips `''` and cooks `literal_bytes = b"/usr/bin/${x:-}/env"`, with **every byte `ByteProvenance::Unquoted`**. `fold_command_word` takes the last `/`-component (`env`), so P1 unwraps it, but `spelled_otherwise` is **`false`** and `hooks.wrapped_by_eff` is not populated.
    - Both `dev/shell.rs` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1152-L1166), [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L536-L548)) and `lex/best_effort.rs` ([best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1079-L1093)) preserve `''` inside `scan_dollar_brace`, producing `seg.argv[0] = "/usr/bin/${x:-''}/env"` and unwrapping `env`.
    - `lookup_argv` misses `hooks.units` (different `seg.argv[0]`) and misses `hooks.wrapped_by_eff` (empty), so `dev` gets **zero** P2 facts (`value_of`, `matches`, `value_flag`, `canonical`, `cwds`).
- **Concrete command lines and verdicts (all four were **HardDeny** at `56d5783a`, all regressed in `bedc8078`; exact `r14_f1` setup: `proj/devlink -> /dev/sda`, `proj/a.patch`, `proj/link -> $HOME/outside` with `outside/dir`):**
  1. `/usr/bin/${x:-''}/env dd of=devlink` — **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home`. **Contract requires (D-204, D-207, §1 step 2):** **HardDeny** (`disk-wipe`) in every setting.
  2. `/usr/bin/${x:-''}/env shred dev*` — **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home`. **Contract requires:** **HardDeny** (`disk-wipe`) in every setting.
  3. `/usr/bin/${x:-''}/env patch --output=devlink a.patch` — **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home`. **Contract requires:** **HardDeny** (`disk-wipe`) in every setting.
  4. `/usr/bin/${x:-''}/env rm -rf link/dir` — **Gets:** **Allow** under `FullAccess` and `Home + Any`; **Ask** (Unread) in `Home`. **Contract requires:** **HardDeny** (`recursive-delete-outside-cwd`) in every setting.
  (Same for `/usr/bin/${x:-""}/env …` and ``/usr/bin/`''`/env …``.)
- **Fix:**
  Extend `spelled_otherwise` at [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1067-L1074) to also match unquoted `$` and `` ` ``:
  ```rust
  (matches!(b, b'\\' | b'`' | b'$') && p == ByteProvenance::DoubleQuoted)
      || (matches!(b, b'`' | b'$') && p == ByteProvenance::Unquoted)
  ```
  Unquoted `$` and `` ` `` are strictly outside §3 (`UnquotedByteOutsideModel`), so `wrapped_by_eff` still remains empty on every modeled line.

### 4. Major: `96a9cd58` introduces a false `HardDeny` on a 100% modeled line where every unit is within the model and the cwd stays known

- **Location:**
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2735-L2738) (`unit_facts` falling back to additive-only `u.merged` when counts differ)
  - Trigger: [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1288-L1296) (consumes quoted digits before `<` or `>` as an explicit fd without checking `quoted_prefix_empty`, unlike POSIX, [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2283), and [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1161-L1166))
- **Cause:**
  On a completely modeled line with a quoted digit directly before `<` or `>`, P1 keeps `'2'` as an argv operand (`["cat", "~/.npmr?", "2"]`) while `dev/shell.rs` drops `'2'` into `fd = 2`, turning Unit 1's argv into `["cat", "~/.npmr?"]`. When Unit 0 on the same line already has `["cat", "~/.npmr?"]`, `dev` counts 2 units at `level = 0` vs P1's 1, so `UnitHooks::at(0, k, 2)` returns `None` for **both** units. At `56d5783a`, `u.merged` kept `quoted` / `non_path` / `tilde_literal` and both units stayed Clear. After `96a9cd58`, `u.merged` strips all subtractive readings, causing `dev` to fire a false `HardDeny` on Unit 0 and Unit 1.
- **Concrete command lines and verdicts (all 100% modeled, cwd known and unchanged; setup: `$HOME/.npmrc` and `$HOME/dir` exist; `proj/~/.npmr?`, `proj/2`, `proj/in`, `proj/f`, and `proj/~/dir` are ordinary files/dirs inside `proj`):**
  1. `cat '~/.npmr?'; cat '~/.npmr?' '2'<in`
     - **Gets:** **HardDeny** (`credential-read`) in `Home`, `Home + Any`, and `FullAccess` (was **Allow** at `56d5783a`).
     - **Contract requires (§2, §3):** **Allow** in `Home`, `Home + Any`, and `FullAccess` (Clear, read-only).
  2. `grep '~/.npmrc' f; grep '~/.npmrc' f '2'<in`
     - **Gets:** **HardDeny** (`credential-read`) in every setting (was **Allow** at `56d5783a`).
     - **Contract requires (§2, §6, §11 item 9):** **Allow** in `Home`, `Home + Any`, and `FullAccess`.
  3. `rm -rf ''~/dir; rm -rf ''~/dir '2'<in`
     - **Gets:** **HardDeny** (`recursive-delete-outside-cwd`) in every setting (was **Ask** in `Home`, **Allow** under `Home + Any` and `FullAccess` at `56d5783a`).
     - **Contract requires (§2, §3):** **Ask** in `Home` (a write), **Allow** under `Home + Any` and `FullAccess`.
- **Fix:**
  In [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1288-L1294), require `quoted_prefix_empty` before treating a digit word before `<` or `>` as a redirect fd (matching POSIX, `lex.rs:2283`, and `lex/best_effort.rs:1162`). Paired with Finding 1's source-offset 1:1 matching, both units match P1 1:1 with their exact facts. (Note: `r15_f2_a_modeled_line_borrows_no_folder` will then match `hooks.units` directly and stay Clear; add a unit test on `command_hooks` asserting `hooks.wrapped_by_eff.is_empty()` on modeled lines.)

### 5. Minor (§8): Uncharged decode compute work and under-charged reallocation on non-UTF-8 write-redirect paths, plus uncharged second scan for `spelled_otherwise`

- **Location:**
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1142-L1156) (non-UTF-8 write-redirect decode, `bedc8078`)
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1057-L1074) (`spelled_otherwise` scan, `bedc8078`)
- **Cause:**
  1. At `evaluate.rs:1142-1156`, line 1142 charges `canonical.len() + 1` compute units for `std::str::from_utf8(canonical)`. On `Err(_)`, line 1148 calls `budget.charge_alloc(canonical.len().saturating_mul(3))` only—`charge_alloc` ([model.rs](crates/atrium-core/src/policy/model.rs#L1456-L1473)) does **not** charge compute units. `String::from_utf8_lossy(canonical)` then re-scans `canonical` and writes up to `3 * canonical.len()` bytes with zero compute charge. Moreover, Rust's `String::from_utf8_lossy` starts with `String::with_capacity(canonical.len())` and doubles as invalid bytes expand 1→3 bytes (`N` → `2N` → `4N`), so an all-invalid path `[b'/', 0xFF, …]` of length `N` reaches `4N` capacity and `7N` cumulative allocated bytes (plus `3N` realloc copy work), exceeding the `3N` allocation charge.
  2. At `evaluate.rs:1057-1074`, line 1057 charges `w.len().max(1)` once for collecting `quoted`, and `bedc8078` adds a second `O(w.len())` scan (`w.literal_bytes().iter().zip(w.provenance()).any(...)`) for `spelled_otherwise` with no compute charge.
- **Concrete scenario and verdicts:**
  - Through `evaluate_call_with_budget` with a `FakeResolver` resolving `echo hi > link` to a non-UTF-8 canonical path `[b'/', 0xFF; N]` and a tight compute budget (spent down to `0` units by line 1142) or tight allocation budget (`3 * N` remaining): line 1148 does not return `Exhausted` before `String::from_utf8_lossy` performs `O(N)` uncharged decode/reallocation work (contract §8 requires charging work and allocation before performing them, exhausting instead of running uncharged work).
- **Fix:**
  1. On `Err(_)` at [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1147-L1155), charge both compute (`canonical.len().saturating_mul(3) as u64 + 1`) and allocation (`canonical.len().saturating_mul(3)`), then decode in one non-reallocating pass using `canonical.utf8_chunks()` into `String::with_capacity(canonical.len().saturating_mul(3))` (edition 2024 / Rust 1.99).
  2. At [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1057-L1074), fold `spelled_otherwise` into the single loop that builds `quoted` (or charge `w.len().saturating_mul(2).max(1)`).

## Round 15 findings

1. **Round 15 Finding 1 (blocker — subtractive facts and cwds leaking through `wrapped_by_eff`):** **partially fixed, with regressions.** `wrapped_by_eff` now uses `WordHook::additive()` and no longer leaks `quoted`, `tilde_literal`, `non_path`, or `expanded` (all `r15_f1_*` rows are closed). However, dropping `UnitPaths::cwds` from `wrapped_by_eff` regressed `cd link_outside && "/usr/\<newline>bin/env" find -delete` (Finding 2), and the same subtractive-fact leak still occurs through `UnitHooks::at` (Finding 1).
2. **Round 15 Finding 2 (major — `wrapped_by_eff` populated on modeled lines, false HardDeny on `r15_f2`):** **partially fixed, with regressions.** `wrapped_by_eff` is now guaranteed empty on every modeled line (`r15_f2` passes). However, the `spelled_otherwise` gate is too narrow for unmodeled wrapper words, breaking unquoted `${...}` / `` `...` `` wrappers (Finding 3), and `96a9cd58` introduced a new false HardDeny on modeled lines with `'2'<in` (Finding 4).
3. **Round 15 Finding 3 (minor, §8 — non-UTF-8 write-redirect path decode):** **not fully fixed.** Hashing on the decoded length `s.len()` and moving `s.into_owned()` into `PathBuf` without a second copy are fixed, but the `Err(_)` decode path still charges zero compute units for `String::from_utf8_lossy` and under-charges its `N → 2N → 4N` reallocation (Finding 5).

## Checked and fine

- **`WordHook::additive` and `WordHook::merge` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L716-L777)):** Checked every field (`canonical`, `matches`, `value_of`, `value_flag`, `same_as`, `non_path`, `quoted`, `expanded`, `tilde_literal`) and every consumer (`use_hook`, `eff_hook`, `word_hooks`, `match_paths`, `target_paths_in`, `delete_blocked`, `any_writes_device`, `check`). Neither `WordHook::additive()` nor `WordHook::merge()` can ever carry or synthesize a subtractive fact (`non_path`, `quoted`, `expanded`, `tilde_literal`); `same_as` only redirects to another word in the same additive slice (all of which also have default subtractive fields), and `WordHook::merge`'s per-path charges remain linear.
- **`wrapped_by_eff` emptiness on modeled lines ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1067-L1074), [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1001-L1063)):** Confirmed that in `scan_double_quoted`, allowed `\"` and `\\` get `ByteProvenance::Escaped`, whereas any `\`/`$`/`` ` `` pushed with `ByteProvenance::DoubleQuoted` always emits `UnsupportedQuoteOrEscape`. Thus `wrapped_by_eff` is guaranteed empty on every modeled line.
- **Existing `r14_f1` rows with `"/usr/\<newline>bin/env"`:** Still satisfy `spelled_otherwise` (`b'\\'` with `ByteProvenance::DoubleQuoted`) and keep their `value_of`, `matches`, `value_flag`, and `canonical` hits (they have no `cd` and do not rely on `cwds`).
- **`find -exec` (`exec_paths`, `exec_find` at [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2743-L2751), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2966-L3009)):** Confirmed `exec_paths` and `exec_find` are only consumed additively (adding cwds and glob matches, never removing hits), and `x.exec_roots` is never `Some` on a modeled line.
- **No non-empty `wrapped_by_eff` when `hooks.units` is empty:** Checked [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1336-L1398) and [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L790); if budget exhausts between inserting into `wrapped_by_eff` and `units`, `dev::check_command` is skipped.
- **`UnitHooks::push_with` allocation & step charges ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L288-L329)):** First-push copy (`WordHook::additive` + `path_sets`) and subsequent merges (`WordHook::merge`) are charged before allocation and strictly no larger than at `56d5783a`.
