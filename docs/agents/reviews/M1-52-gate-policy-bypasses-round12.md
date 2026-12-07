Saved by the orchestrator from `.orchestration/logs/M1-52-review12-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `edc33d1c`. Before the review, the orchestrator's verification on a merge with `dev` (`c3732827`) passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1331 passed / 0 failed; policy suites as fast as `dev`. Scoped to the round 11 diff; D-208 stated. Round 12 rework follows under D-120.

# M1-52 review, round 12 (Neon)

## Verdict

**request changes**

Three findings in `33aeef01..HEAD` (2 blockers, 1 major). Two are direct regressions from `33aeef01` to Allow under FullAccess/Any (and Ask in Home) on `disk-wipe` writes to `/dev/sda`; the third leaves Round 11 finding 2 broken on repeated `of=…` glob operands, causing a false HardDeny on a fully modeled line.

## Findings

### 1. [Blocker] `any_writes_device` deduplicates only by cooked word text, bypassing `value_flag` when a quoted word precedes an unquoted glob

- **Where:** [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3669-L3704) (`any_writes_device` line 3680; `writes_device` lines 3691–3698).
- **Cause:** `03932ed3` replaced `value_hooks` (which scanned every argv word of the unit matching the value spelling) with a per-position `self.eff_hook(i, j)` check of `h.value_flag` inside `writes_device`. Unlike `dd` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3499-L3524)), which keeps a separate `seen_hooks: HashSet<*const WordHook>`, `any_writes_device` still gates `writes_device(i, j, w, m)` solely behind `seen.insert(w.as_str())`. When an earlier quoted word has the same cooked text as a later unquoted glob, `j1` checks its own empty `value_flag` and inserts `w.as_str()` into `seen`, and `j2` is skipped completely so its `value_flag` (`/dev/sda`) is never checked.
- **Concrete case:**
  - Fixture (as in `r11_f1_globbed_writes_split_each_match_at_its_first_equals`): `proj/devlink -> /dev/sda`, ordinary `proj/--output=devlink`, ordinary `proj/a.patch`.
  - Command: `patch -z '--output*' --output* a.patch` (also `patch -z '--output=dev*' --output=dev* a.patch` — which was HardDeny `disk-wipe` at `33aeef01` — and `patch -z '[-]-output=devlink' [-]-output=devlink a.patch`). Every part is within §3–§5 (single quotes, unquoted glob, unknown tool `patch`, known cwd `proj`). The shell passes `-z --output* --output=devlink a.patch`, so `patch` uses `--output*` as its backup suffix and writes directly to `/dev/sda`.
  - **Actual verdict:** Ask in `Home`; **Allow** under an unscoped `Any` rule and under `FullAccess`.
    - P1 keeps `argv[2]` (`'--output*'`, `SingleQuoted`) and `argv[3]` (`--output*`, `Unquoted`). `resolve_kv_hard_deny_aliases` populates `words[3].value_flag = ["/dev/sda"]` and leaves `words[2].value_flag = []`; `same_as` is `None` because their `quoted` vectors differ.
    - In `any_writes_device`, `j = 2` inserts `"--output*"` into `seen`, sees `words[2].value_flag == []` (and `is_device` sees only `proj/--output*` and `proj/--output=devlink`), and returns `false`. `j = 3` hits `seen.insert("--output*") == false` and skips `writes_device(i, 3, "--output*", m)`.
  - **Contract verdict** (§1 step 2, §5, D-207): **HardDeny `disk-wipe`** in every setting (`Home`, `patch` prefix rule, `Any` rule, `FullAccess`).
- **Fix:** In `any_writes_device` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3669-L3704)), decouple the per-position `eff_hook(i, j)` `value_flag` check from `seen: &mut HashSet<&'w str>` using a charged `HashSet<*const WordHook>` (shared across lines 3527 and 3552 alongside `seen_device`, mirroring `dd` at lines 3499–3524). Because identical repeated glob operands share one `*const WordHook` through `same_as`, linearity on repeated operands is preserved.

### 2. [Blocker] Removing redirects from `by_word` and limiting `lookup_argv` to empty-`eff` exact `seg.argv` regresses wrapped output redirects to `/dev/sda` from HardDeny to Allow

- **Where:** [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2647-L2657) (`lookup_argv`), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2676-L2724) (`unit_facts`), and [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1088-L1111) / [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1243-L1257) (`command_hooks`).
- **Cause:** `03932ed3` stopped putting redirect canonicals into `Hooks::by_word` and introduced `lookup_argv` so units `dev` unwraps further than P1 could still find their `UnitPaths::redirects`. However, `lookup_argv` only falls back to `x.seg.argv` when `x.eff.is_empty()` and only checks `hooks.units.contains_key(&x.seg.argv)`. That drops P2's resolved redirect targets (which P2 resolves precisely to `/dev/sda`) in two cases that all hit HardDeny `disk-wipe` at `33aeef01`:
  1. **Partially unwrapped empty-`eff` units** (direct sibling of `r10_f1`/`r11_f3`'s `exec > f`): `command exec > f`, `time exec > f`, `command -- exec > f`. P1 strips `command` and stops at bare `exec`, keying `hooks.units` by `["exec"]`. `dev` strips both (`x.seg.argv = ["command", "exec"]`, `x.eff = []`). Neither `x.seg.argv` nor `x.eff` is in `hooks.units`.
  2. **Non-empty `eff` where `dev` unwraps a wrapper P1 kept:** `command -p echo hi > f`, `env -u X echo hi > f`, `env X=1 echo hi > f`, `nohup echo hi > f`, `nice -10 echo hi > f`, `time -p echo hi > f`. P1 keys `hooks.units` by the full `x.seg.argv`, while `dev` has non-empty `x.eff = ["echo", "hi"]`. `lookup_argv` sees `!x.eff.is_empty()`, returns `&["echo", "hi"]`, and misses (or, in `echo hi; command -p echo hi > f`, collides with the first `echo hi` unit's empty `UnitPaths`).
- **Concrete case:**
  - Fixture (as in `r11_f3_a_redirect_reads_only_its_own_units_paths`): `proj/f -> /dev/sda`.
  - Commands: `command exec > f`, `command -p echo hi > f`, `env -u X echo hi > f`, `echo hi; command -p echo hi > f`. In POSIX `sh`/`bash`/`zsh`, each opens `f` (`/dev/sda`) for writing/truncation.
  - **Actual verdict:** Ask (Unread) in `Home`; **Allow** under an unscoped `Any` rule and under `FullAccess`. (All four returned HardDeny `disk-wipe` in every setting at `33aeef01`.)
  - **Contract verdict** (§1 step 2, §3 redirects, D-204, D-207 — same basis as `exec > f` in `r10_f1` and `r11_f3`): **HardDeny `disk-wipe`** in every setting.
- **Fix:**
  1. In `lookup_argv` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2647-L2657)), whenever `x.seg.argv != x.eff`, charge `strings_bytes(&x.seg.argv)` (and account for it in `unit_facts`'s second loop) and check `hooks.units.contains_key(x.seg.argv.as_slice())` **before** falling back to `&x.eff` (not gated on `x.eff.is_empty()`). That handles both non-empty `eff` mismatches and `echo hi; command -p echo hi > f` without cross-unit leakage.
  2. In `command_hooks` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1243-L1257)), for a P1 unit that stripped one or more wrappers (`!u.removed_wrappers.is_empty()`) and stopped early (`UnsupportedWrapperForm` or `MaxWrapReached`, e.g. `command exec > f`, `command env -u X echo hi > f`, `command`×9 `echo hi > f`), key it in `hooks.units` by its full pre-unwrap argv (`removed_wrappers` words followed by `u.argv`, charged first, with matching default `WordHook`s prepended so `k0 = 0` aligns `use_hook`/`eff_hook`).

### 3. [Major] `command_hooks` counts `literal_kv`'s `value_of`/`value_flag` as P2-recorded facts, breaking `same_as` on repeated `of=…` glob operands (false HardDeny)

- **Where:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1198-L1235) (specifically lines 1216–1227), interacting with `resolve_kv_hard_deny_aliases` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1523-L1547)) and `paths/command.rs` ([command.rs](file:///Users/pedro/atrium-core/src/policy/v4/paths/command.rs#L675-L678)).
- **Cause:** P2 skips a repeated glob operand in `seen_globs`, leaving its `WordHook` with `expanded = false`, `canonical = []`, and `matches = []`. However, `resolve_kv_hard_deny_aliases` still runs `literal_kv` on that repeated operand whenever its text contains `=`. For an operand starting with `of=` (or a flag `key=`), `resolve_word_target` resolves the literal RHS against the existing cwd to `TargetResolution::Resolved` ([resolve.rs](crates/atrium-core/src/policy/v4/paths/resolve.rs#L546-L603)), and `command_hooks` pushes that path into `words[k].value_of` (or `value_flag`). Then lines 1216–1220 check:
  ```rust
  let recorded = h.expanded
      || !h.canonical.is_empty()
      || !h.matches.is_empty()
      || !h.value_of.is_empty()
      || !h.value_flag.is_empty();
  ```
  Because `value_of` is non-empty, `recorded` is `true`, so `words[k].same_as` stays `None` while `words[k].expanded` stays `false`. `dev` then treats the repeat as unexpanded and falls back to `hooks.expand` at `dev`'s own (wrong) cwd.
  (In the same loop, `first` also starts at `k = 0` and records unrecorded words, so an unrecorded earlier word with the same key—e.g. `cat -* -- -* -*` or `a* a* a*`—shadows the later recorded glob in `first`.)
- **Concrete case:**
  - Fixture: `~/.ssh/id_rsa` = `"secret"`, ordinary `proj/of=a1`, `proj/other/of=a1 -> ~/.ssh/id_rsa` (no `proj/other/a*`).
  - Command: `env cd other && cat of=a* of=a*` (compare with `env cd other && cat of=a*`, which is Clear). Every unit is within the model (§3, §4 `env`, §5, §6 `cat`), and the cwd stays known (`proj`, D-205, same structure as `r11_f2`'s `env cd other && cat a* a*`). The shell stays in `proj`, expands `of=a*` to `of=a1`, and `cat` reads only the ordinary `proj/of=a1`.
  - **Actual verdict:** **HardDeny `credential-read`** in every setting (`Home`, `Any`, `FullAccess`).
    - `argv[1]` (`of=a*`) has `expanded = true`, `matches = [proj/of=a1]`, `value_of = [proj/a*, proj/a1]` → `Use(Argv(1))` checks only `[proj/of=a1]` (no hit); `Use(FromArgv(1), "a*")` expands `proj/other/a*` → `[]` (no hit).
    - `argv[2]` (`of=a*`) is skipped by P2's `seen_globs`, gets `value_of = [proj/a*]` from `literal_kv`, so `recorded == true` and `same_as` remains `None` with `expanded == false`. `Use(Argv(2))` has a different `UseKey` from `Argv(1)`, misses `wh.whole && wh.hook.expanded`, falls back to `hooks.expand.matches("proj/other/of=a*")`, resolves `proj/other/of=a1 -> ~/.ssh/id_rsa`, and hits `credential-read`.
  - **Contract verdict** (§1, §2, §5, D-205): **Clear** — Ask in `Home` (glob), **Allow** under an unscoped `Any` rule and under `FullAccess` (identical to `env cd other && cat of=a*`).
- **Fix:** In `command_hooks` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1198-L1235)), skip `k == 0`, compute `let p2_recorded = h.expanded || !h.canonical.is_empty() || !h.matches.is_empty();` (excluding `value_of`/`value_flag`), and only insert `p2_recorded` indices into `first`:
  ```rust
  if p2_recorded {
      first.entry(key).or_insert(k);
  } else if let Some(&j) = first.get(&key) {
      repeats.push((k, j));
  }
  ```
  (The first recorded occurrence already holds all `literal_kv` and glob-match entries in its `value_of`/`value_flag`, so pointing the repeat to `j` via `same_as` is a strict superset.)

## Round 11 findings

1. **Round 11 finding 1** (globbed `key=value`/`--flag=value` with wildcard over `=` or key, or `.`/`..` in value): **partially fixed** — `Target::spelled`, splitting every glob operand's established matches at their first `=`, and `dd`'s `seen_hooks` work for all single-occurrence forms and for `dd 'of*' of*`, but **not fixed** for a known writer when a quoted word with the same text precedes the unquoted glob (**Finding 1**).
2. **Round 11 finding 2** (repeated glob operand losing P2's facts in `dev`): **partially fixed** — `WordHook::same_as` fixes plain repeated globs (`cat ../secret* ../secret*`, `cat a* a*`), but **not fixed** when `literal_kv` populates `value_of`/`value_flag` on the repeat (**Finding 3**).
3. **Round 11 finding 3** (redirect targets leaking across units via `by_word`): **fixed for cross-unit leakage**, **regressed on wrapped redirects** (**Finding 2**).
   - `cat < f; cd sub && echo hi > f` and `cat f; cd sub && echo hi > f` stay Clear.
   - `cat < f; cd sub && > f` giving HardDeny `disk-wipe` is consistent with the contract: `> f` is Unread in P1 under §3 (zsh `$NULLCMD` divergence, [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1991-L2001)), P1 Unread stops `cd` following (D-201 round 2), D-206 checks the last known cwd (`proj/f -> /dev/sda`) and keeps a hard-deny hit there in every setting, and D-207 passes the unit's redirect target to `dev`'s `disk-wipe` check. No contract text forbids HardDeny on this line.
4. **Round 11 finding 4** (`dd if=a* of=a*` leaking `if=` into `of=`): **fixed** — `value_hooks` is removed, values are tagged with `ValueKey::{Of, Flag, Other}`, and `dd` reads only `value_of`.
5. **Round 11 finding 5** (§8 quadratic `by_word` dedupe and uncharged scans): **fixed** — `Hooks::by_word` is now `HashMap<String, HashSet<PathBuf>>` inserted via charged `by_word_insert` (with linearity unit test `m1_52_r11_by_word_set_is_linear_in_its_paths`), `has_unquoted_glob()` in [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L661-L665) and [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1509-L1510) are charged first, `Word::derived` is charged for compute and allocation, fresh redirect map/set nodes are charged, and `r11_f5` is sized per D-208.

## Checked and fine

- **`Target::spelled` ([glob.rs](crates/atrium-core/src/policy/v4/paths/glob.rs#L903-L934)):** preserves `.` and `..` relative to expansion cwd for relative patterns (including `of=sub/../*`, `of=./dev*`, `of=/dev/sd*`, `of=s*/../*`), stays `None` on no-match fallback and variant-only matches, and charges scan and allocation before construction.
- **`dd` `value_of` handling ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3492-L3525)):** tracks `seen_of: HashSet<&str>` and `seen_hooks: HashSet<*const WordHook>` separately, charged before insertion, so `dd 'of*' of*` and `dd of*` hit `disk-wipe` while `dd if=a* of=a*` and `dd if=a1 of=a2` stay Clear.
- **`WordHook` 4-list merge accounting ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L301-L306), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L735-L817)):** `deep_bytes`, `path_sets`, `merged_seen`, and `merge` all account for `value_of` and `value_flag` and charge lookups and new copies before allocation; `same_as` is retained on merge only when both units agree.
- **`by_word_insert` and §8 charges in `33aeef01..HEAD` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1266-L1286), [tests.rs](crates/atrium-core/src/policy/v4/evaluate/tests.rs#L1082-L1122)):** compute and allocation are charged before lookups and inserts, repeats allocate nothing, and `target_paths_in` charges `word.len() + 1` before `by_word.get(word)`.
- **Clippy cleanup (`edc33d1c`, `UnitCwdMap` in [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1629)):** pure type alias, no behavior change.

