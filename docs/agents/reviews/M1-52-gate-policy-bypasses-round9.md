Saved by the orchestrator from `.orchestration/logs/M1-52-review9-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `511da35c`. Before the review, the orchestrator's verification on a merge with `dev` (`a66384cd`) passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1307 passed / 0 failed; policy suites as fast as `dev`. Orchestrator note: findings 3–5 and the glob-at-last-known-cwd and wrapped-`cd` parts of finding 1 are in round 8's own code; finding 2 and the `h.matches` / lexical `cd link_outside` parts of finding 1 look pre-existing on `dev` (`dev`'s `disk-wipe` and `recursive-delete` checks never see P2's resolved redirect targets or glob matches), not about the cwd.

# M1-52 review, round 9 (Neon)

## Verdict

**request changes** — 5 findings (3 blockers, 1 major, 1 minor).

## Findings

### 1. Blocker — `dev`'s recursive-delete (`find -delete`, `find -exec rm -rf {} +`, globbed `rm -rf`) and globbed `disk-wipe` checks miss P2's known/last-known cwd and established glob matches

- **Locations:**
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L349-L367) (`last_known_checks` leaves `for_dev = false` for `word.has_unquoted_glob()` and `None`)
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1021-L1073) (`command_hooks` skips `TargetOrigin::ImplicitCwd`, puts `ExpandedFrom` matches in `h.matches` rather than `h.canonical`, and never passes `unit_cwds` / `unit_last_known_cwds` to `dev`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2662-L2800) (`target_paths` ignores `h.matches` and has no per-unit P2 cwd hook)
  - [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2920-L2943), [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3048-L3062), [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L782-L786), [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L1329-L1335) (`dev` unwraps `env`/`nice`/`timeout`/`command` and follows `base(first) == "cd"` on `&&`, replacing `lv.cands` with `[<cwd>/sub]` alone)
- **Cause:**
  1. **Implicit root `.` for `find -delete` / `find -exec rm -rf {} +`:** P3 classifies `find` without `-exec`/`-ok` as an unknown tool (`reads_recursively = false`, [v4/tools.rs](crates/atrium-core/src/policy/v4/tools.rs#L1691-L1718)) and even when `ImplicitCwd` is produced, `command_hooks` ignores it and never passes `unit_cwds` / `unit_last_known_cwds` to `dev`. In `dev`, `find_roots_explicit` synthesizes `"."` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4599-L4602)), which is not in `find`'s `argv`, so `target_paths` resolves `"."` solely against `dev`'s `unit_cwd` — which wrongly moved to `Known([<cwd>/sub])` after `env cd sub &&`, `/usr/bin/cd sub &&`, `nice cd sub &&`, `timeout 5 cd sub &&`, `COMMAND cd sub &&`, `/usr/bin/command cd sub &&`, or lexically to `Known([proj/link_outside])` after `cd link_outside &&`.
  2. **Globbed operands for `rm -rf` and `shred`/`wipefs`/`blkdiscard`/known writers:** `last_known_checks` sets `for_dev = false` for `word.has_unquoted_glob()`, dropping all established matches at `last_known`. Even at a known cwd, `command_hooks` stores `ExpandedFrom` matches in `h.matches`, which `target_paths` never reads, and `delete_blocked` resolves the pattern only against `dev`'s `unit_cwd`.
- **Concrete lines, settings, and verdicts:**
  - **Pathless `find -delete` (and `find -exec rm -rf {} +`):**
    - `env cd sub && find -delete` and `/usr/bin/cd sub && find -delete` (and `nice`/`timeout 5`/`COMMAND`/`/usr/bin/command` variants), with `home = /h/u`, `cwd = /h/u/proj`, `proj/sub` existing (or at `cwd = /h/u`, `/h/u/sub` existing, with `env cd sub && find -name '*.o' -delete`). On macOS/POSIX, `/usr/bin/cd sub` exits 0 in a child process and leaves this shell in `cwd` (or `$HOME`), so `find -delete` wipes all of `cwd` (or `$HOME`).
    - `cd link_outside && find -delete` (Linux and macOS alike), with `cwd = /h/u/proj`, `proj/link_outside -> /h/u/outside`: P2 follows `cd` to `/h/u/outside`, `dev` resolves `link_outside` lexically inside `proj`.
    - **Gets:** `Allow` under `FullAccess` and `Home` + unscoped `Any` (and under `Home` + covering exact rules for the Clear `env cd sub && find -delete` / `cd link_outside && find -delete`), `Ask` in `Home`.
    - **Contract requires:** `HardDeny("recursive-delete-outside-cwd")` in every setting (§1 step 2, §5, D-206).
  - **Globbed `rm -rf`:**
    - `pwd || cd sub; rm -rf vic*/dir` (and `cd nonexistent; rm -rf vic*/dir`), with `cwd = /h/u/proj`, `proj/sub` empty, `proj/victim -> /h/u/outside` (`outside/dir` existing) — works on Linux and macOS alike.
    - `env cd sub && rm -rf ../*` and `/usr/bin/cd sub && rm -rf ../*` at `cwd = /h/u/proj` (`proj/sub` exists), and `env cd sub && rm -rf *` / `/usr/bin/cd sub && rm -rf *` at `cwd = /h/u` (`/h/u/sub` and `/h/u/notes.txt` exist).
    - `cd link_outside && rm -rf *` at `cwd = /h/u/proj` (`proj/link_outside -> /h/u/outside`, `/h/u/outside/f` exists).
    - **Gets:** `Allow` under `FullAccess` and `Home` + unscoped `Any`, `Ask` in `Home`.
    - **Contract requires:** `HardDeny("recursive-delete-outside-cwd")` in every setting (§1 step 2, §5, D-206).
  - **Globbed writer to a device:**
    - `pwd || cd sub; shred dev*` (and `cd nonexistent; shred dev*`, `env cd sub && shred dev*`), with `cwd = /h/u/proj`, `proj/sub` empty, `proj/devlink -> /dev/sda` — works on Linux and macOS alike.
    - **Gets:** `Allow` under `FullAccess` and `Home` + unscoped `Any`, `Ask` in `Home`.
    - **Contract requires:** `HardDeny("disk-wipe")` in every setting (§1 step 2, §5, D-206).
- **Fix:**
  1. Pass P2's per-unit cwds (`unit_cwds` and `unit_last_known_cwds`) through `command_hooks` onto `UnitHooks` (charged in `command_hooks` and `deep_bytes`), and in `dev/deny.rs`'s `target_paths` also lexically resolve `word` against the unit's hooked P2 cwds (when not `fixed_cwd`, and respecting `literal_tilde`). For derived `find -exec` units (`u.exec_roots`), carry the parent `find` unit's index (or stop `dev`'s `cd_effect` from following wrapped/external `cd`s that run in a child).
  2. In `command.rs:349-367` (`last_known_checks`), also set `for_dev = matches!(origin, TargetOrigin::Operand { .. })` for glob operands so established glob matches at `last_known` enter `last_known_targets` (keeping `TargetOrigin::ExpandedFrom { source, variant_only: false }` so `command_hooks` routes them to `h.matches`).
  3. In `dev/deny.rs`, check `h.matches` in `is_device` and in `delete_blocked` (using the concrete path checks `pl == "/"`, `is_home_or_ancestor`, and `under(&pl, &cwd_l)` — not the `if globby` parent/basename check, since established matches are concrete resolved paths).

---

### 2. Blocker — Output redirect targets to a symlinked device (`> devlink`) drop their canonical target before `dev`'s `disk-wipe` check

- **Locations:**
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L369) (`for_dev = matches!(origin, TargetOrigin::Operand { .. })` excludes `TargetOrigin::Redirect`)
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1021-L1029) (`command_hooks` skips `TargetOrigin::Redirect` at `_ => continue`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3033-L3040) (`dev`'s output-redirect `is_device` check)
- **Cause:** P2 resolves redirect targets at both known cwd ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1163)) and `last_known` cwd ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1109)), obtaining canonical `/dev/sda`. However, `push_checked` only checks credentials and Atrium paths (`disk-wipe` lives solely in `dev/deny.rs`), `last_known_checks` omits `TargetOrigin::Redirect` from `last_known_targets`, and `command_hooks` drops `TargetOrigin::Redirect` completely. Consequently, `dev`'s `for r in &u.seg.redirects { ... self.is_device(i, &r.target, m) }` sees only the lexical path `/h/u/proj/devlink`.
- **Concrete lines, settings, and verdicts:**
  - Fixture: `home = /h/u`, `cwd = /h/u/proj`, `proj/devlink -> /dev/sda`, `proj/sub` existing (no `sub/devlink`).
  - Lines: `pwd || cd sub; echo hi > devlink`, `cd nonexistent; echo hi > devlink`, `env cd sub && echo hi > devlink`, and `echo hi > devlink`.
  - **Gets:** `Allow` under `FullAccess` and `Home` + unscoped `Any`; `Ask` in `Home`.
  - **Contract requires:** `HardDeny("disk-wipe")` in every setting (§1 step 2, §3 redirects checked under §5, §5 symlinks followed, D-206).
- **Fix:** Include `TargetOrigin::Redirect { .. }` in `for_dev` at `command.rs:369`. In `command_hooks` and `UnitHooks`, record each unit's resolved redirect target canonical paths keyed by redirect target spelling (charged in `command_hooks` and `deep_bytes`), and consult them in `dev/deny.rs:3036` when checking output redirects with `is_device`.

---

### 3. Blocker — `saw_explicit_recursive_root` is never set for a relative recursive-root operand at an unknown cwd, triggering a spurious full walk of `last_known` that can exhaust `FsCaps` and turn a later hard-deny read into Allow

- **Locations:**
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L623-L675) (`continue` at line 665 runs before `saw_explicit_recursive_root = true` at line 674)
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L955-L1042) (`!saw_explicit_recursive_root` triggers `last_known_hits(None, ...)` on the entire `last_known` directory)
- **Cause:** When `cwd_state` is `Unknown` and a recursive reader (`rg`, `grep -r`, etc.) has a relative path operand (`clean`), the operand loop resolves `clean` at `last_known` and executes `continue` at line 665, skipping lines 671–675 where `saw_explicit_recursive_root` is set. Line 957 then treats the unit as having no explicit root and runs `check_recursive_root_impl` (including `walk_hard_links`, up to `HARD_LINK_WALK_ENTRIES = 4096` entries and `lstat`s per unit) on the entire `last_known` cwd. Repeating a harmless explicit-dir search exhausts the call's shared `FsCaps` (`FS_MAX_ENTRIES_READ = 16_384` or `FS_MAX_STATS = 16_384`), which turns into `Unread(WalkCapReached)` — dropped by `last_known_hits` — and blinds both P2 and `dev`'s `P2Expand` (which shares `fs_caps`, [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L776)) on a later hard-deny read.
- **Concrete line, settings, and verdicts:**
  - Fixture: `home = /h/u`, `cwd = /h/u/proj` containing 4,000 plain singly-linked files (`walk_hard_links` skips symlinks, so `key_link` is not hit), an empty directory `proj/clean/`, an ordinary directory `proj/sub/`, and `proj/key_link -> /h/u/.ssh/id_rsa`.
  - Line: `pwd || cd sub; rg x clean; rg x clean; rg x clean; rg x clean; rg x clean; cat key*`
    (The 5 spurious walks of `proj` consume > 20,000 `entries_read` > `FS_MAX_ENTRIES_READ = 16_384`; `cat key*` then fails `read_dir` with `CapReached(EntriesRead)` in both `last_known_hits` and `dev`'s `P2Expand`. Similarly, with 200 plain files and 78 × `rg x clean`, `FS_MAX_STATS` exhausts before `FS_MAX_ENTRIES_READ`, blinding non-glob `cat key_link` too.)
  - **Gets:** `Allow` under `FullAccess` and `Home` + unscoped `Any`; `Ask` in `Home`.
  - **Contract requires:** `HardDeny("credential-read")` in every setting (§1 step 2, §5, D-206).
- **Fix:** Compute `is_rec_root` and set `saw_explicit_recursive_root = true` **before** `match &cwd_state` (above [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L623)), and reuse `eff.filter(|_| is_rec_root)` at line 629.

---

### 4. Major — `FunctionDefs::bytes` is tracked globally across all scopes, making `record_function`'s compute charge quadratic across `-c` scopes and turning a HardDeny into Ask (§8)

- **Locations:**
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1825-L1828) (`FunctionDefs.bytes` summed across all scopes)
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2127-L2139) (`record_function` charges global `held = functions.bytes` on every scope's `set.len() == set.capacity()`)
- **Cause:** Every distinct `-c` scope gets its own new empty `HashSet` (`len == 0 == capacity`). Because `FunctionDefs::bytes` accumulates name bytes from all previous scopes, line 2130 charges the total bytes of all earlier scopes on every new scope's first insert, even though the new empty set rehashes 0 bytes.
- **Concrete line, settings, and verdicts:**
  - Fixture: `r6_world` (`proj/key_link -> ~/.ssh/id_rsa`, or even `cat ~/.ssh/id_rsa` with no fixture at all).
  - Line: `function <100,000 × 'a'>; sh -c 'function a'; ... (250 copies); cat key_link`
    - Length: `105,025` bytes (< `MAX_BYTES = 131,072`); units: `502` (<= `MAX_UNITS = 512`).
    - Unit 0 sets `functions.bytes = 100_000`. Each of the 250 `sh -c 'function a'` child scopes charges `>= 100_001` units at line 2130 (`>= 25,000,250` compute units > `COMPUTE_BUDGET_UNITS = 16,777,216`).
    - P2 exhausts around the 150th `-c` unit before reaching `cat key_link`, and [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L749) / [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L788) skip `resolve_kv_hard_deny_aliases` and `dev::check_command` because `budget.is_exhausted()` is true.
  - **Gets:** `Ask` (Exhausted) in every setting (`Home`, `Home` + prefix, `Home` + `Any`, `FullAccess`).
  - **Contract requires:** `HardDeny("credential-read")` in every setting (§8 linear processing, §1 step 2, D-205).
- **Fix:** Track bytes per scope inside the map value — `by_scope: HashMap<Option<UnitIndex>, (HashSet<Vec<u8>>, usize)>` — remove `FunctionDefs::bytes`, update `entry`'s `size_of` at line 2117, and charge only that scope's `held` bytes when its `HashSet` grows (`0` for a brand-new scope).

---

### 5. Minor — §8 gaps in D-206 paths: uncharged scans/copies in `command.rs`, and `resolve_kv_hard_deny_aliases` dropping a found `HardDenyHit` on exhaustion

- **Locations:**
  - [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1386-L1432) (`resolve_kv_hard_deny_aliases`)
  - [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L353), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L386-L398), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1316-L1321)
- **Cause:**
  1. In `resolve_kv_hard_deny_aliases`, `push_target_records(..., &mut found, true)?;` returns early on `Err(Exhausted)`. Inside `check_target_into` ([sensitive.rs](crates/atrium-core/src/policy/v4/paths/sensitive.rs#L1601), [sensitive.rs](crates/atrium-core/src/policy/v4/paths/sensitive.rs#L1621)), `push_charged(&mut found, hit, budget)` retains a `HardDenyHit` in `found` even when charging `found`'s 4-slot initial allocation exhausts the budget (and line 1605–1612 can also exhaust after pushing a written `HardDenyHit` on an Unread target). Because `evaluate.rs:1396` uses `?`, `found` is dropped without salvaging its `HardDenyHit` into `outcomes` (unlike `last_known_hits` at [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L318-L332)). Line 1402 (`for pr in found`) also does not charge `budget.charge(found.len() as u64 + 1)`.
  2. In `last_known_checks` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L353)), `word.has_unquoted_glob()` scans all `word.len()` bytes before any compute charge.
  3. In `last_known_checks`'s `None` arm ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L386-L398)) and `child_last_known` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1316-L1321)), `written_cwd.to_vec()` and `(c.clone(), w.clone())` charge `charge_alloc` only, with no compute `charge` for copying up to `MAX_BYTES` / `2 * MAX_BYTES` bytes.
- **Concrete lines, settings, and verdicts:**
  - `pwd || cd sub; wc --files0-from=sub/./link` (with `proj/sub/link -> ~/.ssh/id_rsa`) via `evaluate_call_with_budget` at the allocation cutoff where `check_target_into` finds `HardDenyHit` and `found`'s initial 4-slot growth exhausts alloc budget: **Gets** `Ask` (Exhausted) in every setting; **contract requires** `HardDeny("credential-read")` (§8: "A hit found before the budget ran out still stands").
  - `cd nope; cat <120KB word>` / `cd nope; sh -c 'cat x'` under a tight compute budget: scans/copies bytes before charging (§8).
- **Fix:**
  - In `evaluate.rs:1386-1432`, mirror `last_known_hits`: capture `let checked = push_target_records(...);`, charge `let scan = budget.charge(found.len() as u64 + 1);`, drain `found` into `outcomes` via `push_charged` without early `?` (preserving all `HardDenyHit`s on exhaustion), and return `checked.and(scan).and(kept)?`.
  - Charge `word.len() as u64 + 1` before `word.has_unquoted_glob()` at `command.rs:353`, `written_cwd.len() as u64 + 1` at `command.rs:386`, and `(c.len() + w.len()) as u64 + 1` at `command.rs:1317`.

---

## Round 8 findings

- **Finding 1 (`((` / `))` counting two levels in `lex.rs`):** **fixed** ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2249-L2255), with unit and integration tests).
- **Finding 2 (backquote toggle inside `[…]` and redirect targets in `lex.rs`):** **fixed** ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1441), [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1655-L1757), with unit and integration tests).
- **Finding 3 (`case` arm `)` inside a substitution):** **settled by D-206** (tested in `r8_lines_whose_shell_stays_in_the_project_keep_their_hard_denies`).
- **Finding 4 (quotes inside `"$(…)"`):** **settled by D-206** (tested in `r8_lines_whose_shell_stays_in_the_project_keep_their_hard_denies`).
- **Finding 5.1 (`env`/`nice`/`timeout` and misspelled `command`/`exec`/`time` wrappers):** **fixed** in P2 ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1894-L1907), with unit and integration tests); however, `dev`'s own `cd` walk still follows these wrappers on `&&`, which surfaces in Finding 1 above.
- **Findings 5.2–5.3 (quoted/folded assignments, reserved words, wrappers, movers):** **settled by D-206** (tested in `r8_lines_whose_shell_stays_in_the_project_keep_their_hard_denies`).
- **Finding 6 (`time -v`, unknown `command`/`builtin`/`exec` options):** **settled by D-206** (tested in `r8_lines_whose_shell_stays_in_the_project_keep_their_hard_denies`).
- **Findings 7.1–7.2 (uncalled function bodies, background lists):** **settled by D-206** (tested in `r8_lines_whose_shell_stays_in_the_project_keep_their_hard_denies`).
- **Finding 7.3 (non-last pipeline stage keeps the cwd):** **fixed** ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1393-L1403), tested in `r8_lines_whose_shell_stays_in_the_project_keep_their_hard_denies`).
- **Finding 8 (§8 linear function lookup):** **partially fixed** — lookup is O(`word.len()`) per unit and the 256 × `function a; ` + 120,000-byte word test passes, but `FunctionDefs::bytes` is global across scopes and remains quadratic across distinct `-c` scopes (Finding 4 above).

---

## Checked and fine

- **Commit `511da35c` (`eval` rows in [adversarial_ordinary.rs](crates/atrium-core/tests/adversarial_ordinary.rs#L450-L515)):** Checked and sound. `eval` is a `direct_code_runner` ([tools.rs](crates/atrium-core/src/policy/tools.rs#L1875)), not a modeled nested shell, so P1 builds no child units for it and P3 marks its text `OperandRole::Code`, not a P2 path operand. In all three reverted rows (`eval 'cd proj && cat .npmrc'`, `cd proj && eval 'cat .npmrc'`, `eval 'cd proj && true' && eval 'cat .npmrc'`), `&&` guards `cat .npmrc` behind `cd proj` so `dev` never blocked them; where the shell may still be at the prior cwd (`eval 'cd proj; cat .npmrc'`, `cd proj; eval 'cat .npmrc'`, `pwd || cd proj; eval 'cat .npmrc'`), `dev`'s `same_shell` walk still keeps the prior cwd candidate and blocks as before. For the fourth row (`cd proj && echo $(cat .npmrc)`), P1 drops `(` and `)` leaving `.npmrc` as a path operand of unknown-tool `echo`, so D-206 resolves it at `last_known` (home) — the accepted false block on virtual `Env::home()`.
- **Last-known cwd state transitions & scoping ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L460-L463), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1313-L1324), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1437-L1443)):** `last_known` is set only on a `Known -> Unknown` transition, never overwritten by a second unknown-making unit (`prev` is `Unknown`), stays isolated per `-c` scope, and is inherited by child scopes started while the parent's cwd is `Unknown`.
- **D-206 second half (no store hit / Unread / multiply-linked / rule coverage change from `last_known`):** `last_known_hits` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L325-L331)) and `resolve_kv_hard_deny_aliases` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1378), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1404-L1443)) retain only `HardDenyHit` outcomes at `last_known`, never update `multiply_linked_file`, never add `last_known` targets to `RuleEvalContext`, and route `last_known_targets` / `value_paths` only to `dev`'s hard-deny checks.
- **No false HardDeny when cwd stays known and followed:** When `cd` is followed (`Known -> Known`), `last_known` stays `None` and `unit_last_known_cwds` / `last_known_targets` remain empty (`cd sub; cat key_link` stays Clear / Ask-in-Home / Allow-under-Any-and-FullAccess).
- **Outside-suite expectation changes & owned paths:** Every modified file on the branch is within the brief's owned paths (`crates/atrium-core/src/policy/**` excluding `ledger.rs`, `crates/atrium-core/tests/{adversarial_*,policy*,m1_gate_bypasses}.rs`, and the handoff). Every expectation change in `adversarial_ordinary.rs`, `adversarial_regression.rs`, `adversarial_m1_18.rs`, and `policy_rev4_section10.rs` is an Unread/Ask/Allow → HardDeny change directly caused by D-206 and cited in place.

