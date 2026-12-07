Saved by the orchestrator from `.orchestration/logs/M1-52-review11-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `33aeef01`. Before the review, the orchestrator's verification on a merge with `dev` (`319766a2`) passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1324 passed / 0 failed; policy suites as fast as `dev`. Round 11 was scoped to the round 10 diff (rounds 8–10 each made a full pass). Round 11 rework follows under D-120.

# M1-52 review, round 11 (Neon)

## Verdict

**request changes** (1 blocker, 4 majors — all in `git diff 2dbdfcbd..HEAD`, each concrete and in scope under D-120).

## Findings

### 1. [Blocker] Globbed `key=value` / `--flag=value` operands still bypass to Allow when the glob covers `=`, touches the key, or collapses `.`/`..`

- **Where:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1440-L1447), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1531-L1554), [glob.rs](crates/atrium-core/src/policy/v4/paths/glob.rs#L908-L919), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3405-L3417), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3577-L3586)
- **Cause:** Round 10 finding 2's fix handles only globbed words whose unexpanded text already contains the literal key and `=` (`of=dev*`, `--output=dev*`) and whose `t.written` survives `lexical_spelling` intact:
  1. `evaluate.rs:1440` does `let Some(eq) = bytes.iter().position(|&b| b == b'=') else { continue; };` before reaching the glob-match loop at line 1525, so any glob whose wildcard covers `=` is skipped completely.
  2. In `dev`, `dd`'s check (`deny.rs:3407`) only reads `eff` words starting with literal `"of="`, and `writes_device` (`deny.rs:3581-3585`) only splits words starting with literal `'-'` and containing `'='`. So a glob in the key (or across `=`) never reaches `disk-wipe`, even when `evaluate.rs` populates `value_canonical`.
  3. `evaluate.rs:1537-1554` reconstructs the expanded word from `t.written`, which `glob.rs:919` passed through `lexical_spelling` ([sensitive.rs](crates/atrium-core/src/policy/v4/paths/sensitive.rs#L1351-L1356)). That strips `.` (turning `if=./link` into `if=/link`, so `val` becomes `/link` at root `/`) and pops `key=sub/..` (turning `of=sub/../devlink` into `devlink`, erasing `=`).
- **Concrete lines and verdicts (all fully modeled with a known cwd in `<proj>`):**
  - **Wildcard covers `=`:**
    - `dd if*` with ordinary `proj/if=link` and `proj/link -> ~/.ssh/id_rsa`: gets **Allow** under FullAccess and an unscoped Any rule (Ask in Home); contract (§1 step 2, §5 "Shell globs") requires **HardDeny (`credential-read`)** in every setting.
    - `dd of*` with ordinary `proj/of=devlink` and `proj/devlink -> /dev/sda`: gets **Allow** under FullAccess and an unscoped Any rule (Ask in Home); contract (§1 step 2, §5, D-207) requires **HardDeny (`disk-wipe`)** in every setting.
    - `patch --output* a.patch` with ordinary `proj/--output=devlink`, `proj/a.patch`, and `proj/devlink -> /dev/sda`: gets **Allow** under FullAccess and an unscoped Any rule (Ask in Home); contract (§1 step 2, §5, D-207) requires **HardDeny (`disk-wipe`)** in every setting.
  - **Wildcard in key before `=`:**
    - `dd [o]f=devlink` (or `dd o*=devlink`) with ordinary `proj/of=devlink` and `proj/devlink -> /dev/sda`: gets **Allow** under FullAccess and an unscoped Any rule (Ask in Home); contract requires **HardDeny (`disk-wipe`)** in every setting.
    - `patch [-]-output=devlink a.patch` with ordinary `proj/--output=devlink`, `proj/a.patch`, and `proj/devlink -> /dev/sda`: gets **Allow** under FullAccess and an unscoped Any rule (Ask in Home); contract requires **HardDeny (`disk-wipe`)** in every setting.
  - **`.` / `..` collapsed by `lexical_spelling`:**
    - `dd if=./l*` with ordinary dir `proj/if=`, ordinary file `proj/if=/link`, and `proj/link -> ~/.ssh/id_rsa` (`if=./l*` expands to `if=./link`, `dd` reads `./link`; `t.written` becomes `<proj>/if=/link`, so `resolve_kv_hard_deny_aliases` resolves `/link` at `/` instead of `proj/link`): gets **Allow** under FullAccess and an unscoped Any rule (Ask in Home); contract requires **HardDeny (`credential-read`)** in every setting.
    - `dd of=./dev*` (same with `proj/of=/devlink`, `proj/devlink -> /dev/sda`) and `dd of=sub/../*` (ordinary dirs `proj/of=sub/`, `proj/sub/`, and `proj/devlink -> /dev/sda`; `t.written` collapses `of=sub/..` to `<proj>/devlink`, dropping `=`): get **Allow** under FullAccess and an unscoped Any rule (Ask in Home); contract requires **HardDeny (`disk-wipe`)** in every setting.
- **Fix:**
  1. In `resolve_kv_hard_deny_aliases`, do not skip the glob-match loop when the unexpanded word has no `=` (or empty key/value); run the literal `=` check when present, then still inspect `matches_of` whenever `w.has_unquoted_glob()`, deriving `access` from the expanded match's `key`.
  2. Carry the uncollapsed relative match spelling (`rel` from `glob.rs:908-918`, before `lexical_spelling`) rather than stripping `wc` from `t.written`, so `.` and `key=sub/..` stay intact.
  3. Tag each resolved `value_paths` / `WordHook::value_canonical` entry with its resolved key kind (`Of` for `key == b"of"`, `Flag` for `key.starts_with(b"-") && key.len() > 1`, `Other` otherwise), and have `dev`'s `dd` check inspect `Of`-tagged entries on the unit's operands and `writes_device` inspect `Flag`-tagged entries on the operand. (This also fixes Finding 4.)

### 2. [Major] False HardDeny (`credential-read`) on fully modeled lines with repeated glob operands (`seen_globs` leaves repeated `WordHook.expanded == false`)

- **Where:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L659-L672), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1127-L1134), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3196-L3216), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3300-L3318)
- **Cause:** Commit `d54b5a03` skips expanding a repeated identical glob operand in the same unit (`seen_globs.insert(key)`), emitting no `ExpandedFrom` targets for the repeat's `argv_index`. In `command_hooks`, `h.expanded = true` is set only for the `argv_index` that emitted an `ExpandedFrom` target, so the repeated operand keeps `expanded = false` and `matches = []`. In `dev::Ctx::check`, `seen_uses` includes `(expanded, matches)` in `UseKey`, so the repeat is not deduplicated with the first occurrence, and line 3303 misses `wh.whole && wh.hook.expanded`, falling back to `P2Expand::matches` on `dev`'s lexically resolved path (which disagrees with P2's real cwd after a followed symlink `cd` or a child `env cd`).
- **Concrete lines and verdicts (fully modeled with a known cwd, zero Unread):**
  - Fixture: `proj/safe/sub/` (dir), `proj/safe/secret1` (ordinary file), `proj/dir/link -> proj/safe/sub`, `proj/dir/secret -> ~/.ssh/id_rsa`.
    - Command: `cd dir/link && cat ../secret* ../secret*` (`cd dir/link` is followed by P2 to canonical `proj/safe/sub`, while `dev` resolves it lexically to `proj/dir/link`).
    - Verdict it gets: **HardDeny (`credential-read`) in every setting** (whereas `cd dir/link && cat ../secret*` is Clear and Allow under FullAccess/Any).
    - Verdict contract requires (§1, §2, §5): Clear — **Ask** in Home (glob), **Allow** under FullAccess and an unscoped Any rule (the shell only reads `proj/safe/secret1`).
  - Also `env cd other && cat a* a*` with ordinary `proj/a1` and `proj/other/a1 -> ~/.ssh/id_rsa` (`env` is in §4 and P2 keeps cwd known at `proj` per D-205, while `dev` follows `env cd other` to `proj/other`): gets **HardDeny (`credential-read`) in every setting** instead of **Ask** in Home / **Allow** under FullAccess and an unscoped Any rule.
- **Fix:** In `command_hooks`, propagate `expanded = true` (and share the matches without cloning, e.g. via `Rc<Vec<PathBuf>>` or an index into `words`) from an expanded glob word to every later plain word in the same unit with the same `(argv, quoted, tilde_literal)`. That also avoids the redundant `P2Expand::matches` filesystem scan on `shred a* a* ...` and lets `seen_uses` deduplicate repeats on the first lookup.

### 3. [Major] False HardDeny (`disk-wipe`) from call-wide `hooks.by_word` redirect leakage

- **Where:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1091-L1107), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2952-L2962), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3370-L3383)
- **Cause:** To let `exec > devlink` find its redirect canonicals when `dev` unwraps `exec` to an empty `eff`, `db6384ba` inserts every resolved redirect target of every unit (including read-only `<` redirects) into the call-wide `hooks.by_word` map. Because a redirect target is not in `seg.argv`, `target_paths` (`deny.rs:2952-2962`) always sees `in_unit == false` and merges the entire call-wide `hooks.by_word[word]` into every unit's output-redirect device check.
- **Concrete line and verdict (fully modeled, known cwd at every unit, zero Unread):**
  - Fixture: `proj/f -> /dev/sda`, `proj/sub/` (ordinary enterable dir), `proj/sub/f` (ordinary file or absent).
  - Command: `cat < f; cd sub && echo hi > f` (or `cat < f; cd sub && > f`). Unit 0 only reads `/dev/sda` via `< f` (not a writer); Unit 1 `cd sub` is followed by P2; Unit 2 writes ordinary `proj/sub/f`.
  - Verdict it gets: **HardDeny (`disk-wipe`) in every setting** (Unit 0's `< f` puts `"/dev/sda"` into `hooks.by_word["f"]`, which Unit 2's `> f` check picks up).
  - Verdict contract requires (§1, §2, §5): Clear — **Ask** in Home (output redirect writes), **Allow** under FullAccess and an unscoped Any rule.
- **Fix:** Remove the redirect insertion into `hooks.by_word` at `evaluate.rs:1091-1107`. In `dev/deny.rs::unit_facts`, when `x.eff.is_empty()` and `!x.seg.argv.is_empty()` (covering `exec > devlink`, `command > devlink`, `time > devlink`), fall back to looking up `hooks.units.get(x.seg.argv.as_slice())` so the unit gets its own `UnitPaths::redirects` directly; and have the output-redirect device check consult `unit_paths(i).redirects` (plus cwd resolution) rather than `hooks.by_word`.

### 4. [Major] False HardDeny (`disk-wipe`) on `dd if=a* of=a*` (`value_hooks` ignores the key before `=`)

- **Where:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1531-L1585), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1626-L1630), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2750-L2777), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3405-L3417)
- **Cause:** With round 10 finding 2, `resolve_kv_hard_deny_aliases` populates `words[1].value_canonical` for globbed `if=a*` with the resolved target of `if=a1`. When `dev`'s `dd` check inspects `of=a*`, it calls `is_device(0, "a*", m)` → `target_paths(0, "a*", m)` → `value_hooks(0, "a*", m)`, which matches every argv word where `w.split_once('=')` has `v == "a*"` regardless of `k`, pulling `if=a*`'s device target into the `of=` check.
- **Concrete line and verdict (fully modeled, known cwd, zero Unread):**
  - Fixture: ordinary `proj/if=a1`, `proj/a1 -> /dev/sda`, ordinary `proj/of=a2`, ordinary `proj/a2`.
  - Command: `dd if=a* of=a*` (expands to `dd if=a1 of=a2`, which reads `/dev/sda` and writes ordinary file `a2`).
  - Verdict it gets: **HardDeny (`disk-wipe`) in every setting**.
  - Verdict contract requires (§1, §2, §5): **Ask** in Home (`dd` is an unknown tool), **Allow** under FullAccess and an unscoped Any rule (matching `dd if=a1 of=a2`, which is not `disk-wipe`).
- **Fix:** Tag `value_canonical` entries by key kind (`Of` vs `Flag` vs `Other`, or look up by the exact argv index) as described in Finding 1, so `dd`'s `of=` check never pulls in `if=`'s `value_canonical`.

### 5. [Major, §8] Non-linear (`O(N^2)` / `O(N^3)`) and undercharged `hooks.by_word` deduplication, plus uncharged `has_unquoted_glob()` scans

- **Where:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1096-L1107), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1162-L1175), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1525-L1527), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1557-L1559), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L659-L667)
- **Cause:**
  1. **`hooks.by_word` linear scan (`O(N^2)` comparisons, `O(N^3)` byte comparisons, undercharged, and uncharged key hash):** `hooks.by_word` is `HashMap<String, Vec<PathBuf>>`, and both `evaluate.rs:1096-1107` and `1162-1175` deduplicate via `Vec::contains(&p)` while charging only `seen as u64 + 1` (1 unit per `PathBuf`, ignoring `p.len()`) and calling `hooks.by_word.get(s)` before charging `s.len()`. On a 200-deep nested directory `a/a/.../a` with `"cd a; cat x; ".repeat(200)` (2.6 KiB, 400 units; or `"cd a; > x; ".repeat(200)`, 2.2 KiB), each unit produces a distinct canonical path `p_k` sharing the `<proj>/a/...` prefix; `contains(&p_k)` performs `19,900` path comparisons (`O(N^2)`) and ~3.6M byte comparisons (`O(N^3)`) while charging only `20,100` units. On `"cd a; > x; ".repeat(200)` (or repeated identical redirects), line 1104 also unconditionally clones `s` and charges `s.len() + p.len() + 64` allocation on duplicates.
  2. **Work before charge on `has_unquoted_glob()` and `Word::derived`:**
     - `paths/command.rs:659` (`d54b5a03`) calls `word.has_unquoted_glob()` (scanning up to 128 KiB of `bytes` and `provenance`) before charging `word.len()` (on `cat <120 KiB of 'a'>` or `cat <120 KiB of 'a'>*` with a small budget, the whole scan runs uncharged before `budget.charge`).
     - `evaluate.rs:1525` (`db6384ba`) calls `w.has_unquoted_glob()` with no charge before that scan (line 1439 only charged 1× `bytes.len()` for `position('=')`), and `evaluate.rs:1557` charges allocation (`val.len() * 2 + 64`) before `Word::derived(val.to_vec())` without charging compute for copying `val` and filling its provenance vector (`2 * val.len()` bytes).
- **Contract requirement (§8):** Input processing must be linear in line length, and every scan, hash, copy, and allocation must be charged before the work runs.
- **Fix:**
  1. Remove redirects from `hooks.by_word` (Finding 3) and change `Hooks::by_word` to `HashMap<String, HashSet<PathBuf>>` (or `BTreeSet<PathBuf>`), charging `s.len() + p.as_os_str().len() + 1` before lookup and charging allocation only when inserting a new path.
  2. Charge `word.len() as u64 + 1` before `word.has_unquoted_glob()` at `paths/command.rs:659` (and reuse the boolean at line 721 instead of scanning a second time).
  3. Charge `w.len() as u64 + 1` before `w.has_unquoted_glob()` at `evaluate.rs:1525`, and charge compute `(val.len() * 2) as u64 + 1` alongside `charge_alloc` at `evaluate.rs:1557`.

## Round 10 findings

1. **Finding 1 (bare output redirects to a device):** **fixed for the bypass, regressed on false HardDeny and §8.** Bare redirects (`> devlink`, `>> devlink`, `2> devlink`, `exec > devlink`, `> /dev/sda`, `pwd || cd sub; > devlink`) are now checked before `eff.first()` and return HardDeny `disk-wipe`. However, inserting all redirects into call-wide `hooks.by_word` introduced Finding 3 (false HardDeny on `cat < f; cd sub && echo hi > f`) and part of Finding 5.
2. **Finding 2 (globbed `key=value` / `--flag=value` operands):** **not fully fixed.** `dd of=dev*`, `patch --output=dev* a.patch`, and `env cd other && dd if=l*` are fixed, but wildcards covering `=` (`dd if*`, `dd of*`, `patch --output*`), wildcards in the key (`dd [o]f=devlink`, `patch [-]-output=devlink`), and `.`/`..` collapse in `t.written` (`dd if=./l*`, `dd of=./dev*`, `dd of=sub/../*`) still bypass to Allow (Finding 1), and `dd if=a* of=a*` now false-HardDenies (Finding 4).
3. **Finding 3 (§8 dedupe and charging of `dev`'s new inputs):** **partially fixed.** `UnitPaths` (`BTreeSet`/`BTreeMap`), `UnitHooks::push_with` / `merged_seen`, `target_paths`, `match_paths`, `seen_uses`, `seen_redirects`, `seen_of`, and `seen_device` are fixed and linear on the three original lines, and the §8 reading of the 240-unit `sh -c` line is right (see below). However, `seen_globs` introduced Finding 2 (false HardDeny) and an uncharged `has_unquoted_glob()` scan, and `hooks.by_word` deduplication introduced non-linear `O(N^2)` / `O(N^3)` comparisons (Finding 5).
4. **Finding 4 (`find -exec` reading `find`'s glob matches):** **fixed.** `UnitFacts::exec_find` and `match_paths` cleanly pass `find`'s established glob matches to its `-exec` units (`find vic*/dir -exec rm -rf {} +`, `pwd || cd sub; find vic*/dir -exec rm -rf {} +`, `find . -exec rm -rf vic*/dir \;`, `find . -exec shred dev* \;`).
5. **Finding 5 (test cleanup):** **fixed.** The vacuous `/h/u` half in [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12579-L12600) is gone, and `Want::NotHard` is replaced by exact §2 rows (`b3_unread_rows`) in [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L2443-L2457).

## Checked and fine

- **Orchestrator's §8 reading for Finding 3's 240-unit `sh -c` line:** **Confirmed right.** On `sh -c 'rm -rf <100 a>' _ x; ` + N × `sh -c 'rm -rf <100 a>'; ` + `sudo id`, every phase — P1, P3, P2, `command_hooks` / `UnitHooks::push_with`, `dev`'s `analyze_line_kept`, `dev`'s raw `hard_deny`, and `RawUnits::covers` (matches on the first identical entry in O(1)) — is genuinely linear in N. Because the fixed 16.7M-unit / 8 MiB budget is exhausted linearly before reaching `sudo id` at N = 240, §8 ("Running out of compute is Exhausted"; "Exhaustion: Ask everywhere, unless a higher step of §1 already decided") and §1 step 5 require `Ask (Exhausted)` in every setting, not HardDeny. Resizing the HardDeny row to N = 120, pinning `Want::AskExhausted` at N = 240 in [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L2675-L2713), and asserting linear scaling in `m1_52_r10_merging_identical_units_is_linear` ([dev/tests.rs](crates/atrium-core/src/policy/v4/evaluate/dev/tests.rs#L779-L824)) match the contract.
- **`seen_uses` key completeness (`deny.rs:3160-3216`):** Every field of `Use`, `UnitFacts` (determined by `u.unit`), and `UseHook` consulted in the per-use loop (`3217-3326`, including `ssh_dir_hit`, `reading`, and `literal_tilde_paths`) is covered by `UseKey`, and the hash/set allocation is charged before insertion.
- **`UnitPaths::merge` and `WordHook::merge` (`deny.rs:205-244, 716-758`):** Lookup and new-copy charges happen before each set check and clone; early exit on exhaustion leaves no partial state exposed because exhaustion is sticky and `evaluate_command` skips `dev::check_command` once `budget.is_exhausted()`.
- **`seen_redirects`, `seen_of`, `seen_device` (`deny.rs:3370-3447, 3559-3575`):** Sharing `seen_device` between the `shred`/`wipefs`/`blkdiscard` check and `is_known_writer` is sound, and every set insert is charged for both compute and allocation beforehand.
- **`KvSink::record` (`evaluate.rs:1606-1699`):** Refactors the literal and glob-match keeping paths cleanly while preserving D-206 (hard-deny hits only at the last known cwd, no multiply-linked doubt or rule target there) and round 9 finding 5 (hard-deny hits kept on exhaustion).
- **Round 10 Finding 4 (`exec_find` + `match_paths` dedupe):** Sound across single and multiple `-exec` clauses and properly charged per match hash and clone.

