Saved by the orchestrator from `.orchestration/logs/M1-52-review10-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`; a first try broke on a network error and is kept as `M1-52-review10-neon-try1-neterr.jsonl`), on `agent/opus/M1-52-gate-policy-bypasses` @ `2dbdfcbd`. Before the review, the orchestrator's verification on a merge with `dev` (`67981a19`) passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1317 passed / 0 failed; policy suites as fast as `dev`. Round 10 rework follows under D-120.

# M1-52 review, round 10 (Neon)

## Verdict

**request changes** — 3 blockers, 1 major, 1 minor.

Findings 1 and 2 are concrete paths to **Allow** (under `FullAccess` and unscoped `Any` rules, and **Ask** instead of **HardDeny** in `Home`) on 100% modeled lines with a known cwd. Finding 3 is a set of §8 uncharged scans and quadratic blowups in the new round 9 `dev` inputs that exhaust the default budget on 1–29 KiB lines and downgrade later modeled **HardDeny** hits (`disk-wipe`, `privilege-escalation`) to **Ask (Exhausted)** in every setting. Finding 4 is a gap in the new `find -exec` / `match_paths` wiring, and Finding 5 covers two weak/vacuous round 9 finding 3 tests.

## Findings

### 1. [Blocker] Bare output redirect to a device link (`> devlink`, `2> devlink`, `>> devlink`, `> /dev/sda`) skips `dev`'s redirect check

- **Where:** [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3116-L3121) and [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3190-L3197)
- **Cause:** In `Ctx::check`, the per-unit loop bails out immediately when `u.eff` is empty (`let Some(first) = eff.first() else { continue };` at line 3121), **before** reaching the output-redirect device loop at lines 3190–3197. Both P1 ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L861-L863), [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1826-L1838)) and `dev` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L251-L253)) represent a bare redirect as a unit with `argv = []`, `eff = []`, and `redirects = [Write("devlink")]`. `command_hooks` and `unit_facts` actually populate `UnitPaths::redirects` for the empty-argv unit (`hooks.units[vec![]]`), and P2 resolves `devlink` to `/dev/sda` (Clear, since P2 does not check `/dev/`), but `Ctx::check` skips the unit on line 3121. (The same early `continue` also skips `exec > devlink`, where `dev` unwraps `exec` to `eff = []`.)
- **Concrete lines & fixture:** `r9_world()` (`cwd = /h/u/proj`, `proj/devlink -> /dev/sda`):
  - `> devlink` (also `>> devlink`, `2> devlink`, `2>> devlink`, `pwd || cd sub; > devlink`, `env cd sub && > devlink`, and `> /dev/sda`).
  - All four modeled output redirects with no command word are 100% within §3/§4/§5 (zero Unread outcomes; in POSIX `sh`, `bash`, and `zsh`, `> devlink` opens `/dev/sda` with `O_WRONLY|O_CREAT|O_TRUNC`, and in `zsh` runs `NULLCMD` into it).
- **Verdict got:** **Allow** under `FullAccess` and `Home` + unscoped `Any` Allow rule; **Ask** under default `Home`.
- **Verdict required (§1 step 2, §3 "Redirects", §5, D-206, D-207):** **HardDeny (`disk-wipe`)** in every setting.
- **Fix:** Move the `for r in &u.seg.redirects` device check (with budget charging and target deduplication; see Finding 3) **above** `let Some(first) = eff.first() else { continue };` at [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3121). Add gate tests for `> devlink`, `>> devlink`, `2> devlink`, `pwd || cd sub; > devlink`, and `> /dev/sda`.

### 2. [Blocker] Globbed `key=value` / `--flag=value` operands (`dd of=dev*`, `patch --output=dev*`, `env cd other && dd if=l*`) bypass hard-deny resolution

- **Where:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1361-L1465) (`resolve_kv_hard_deny_aliases`) and [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3139-L3146), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3293-L3312)
- **Cause:** When an unquoted `key=value` or `--flag=value` word contains a glob (`of=dev*`, `--output=dev*`, `if=l*`), `sh`, `bash`, and `zsh` expand the **whole word** against `cwd` (`of=dev*` → `of=devlink`, `if=l*` → `if=link`), and then the tool splits the expanded word on `=` and opens the value (`devlink`, `link`) relative to `cwd`:
  1. `resolve_kv_hard_deny_aliases` only inspects the unexpanded `u.argv` word (`of=dev*`), slices after `=` to `"dev*"`, and calls `resolve_word_target` (literal resolution, not glob expansion), recording `/h/u/proj/dev*` in `value_paths` and finding no hit.
  2. P2 expands the whole word (`of=dev*` → `proj/of=devlink`), which only checks the matched entry `proj/of=devlink` itself (an ordinary empty file), never the value `devlink` after `=`.
  3. In `dev/deny.rs`:
     - For `dd`, lines 3139–3145 strip `"of="` and call `is_device(i, "dev*", m)`, where `match_paths(i, "dev*", m)` finds no argv word equal to `"dev*"` (so even if `proj/of=devlink` itself linked to `/dev/sda`, `match_paths` returns `[]`; and when `proj/of=devlink` is an ordinary file while `proj/devlink -> /dev/sda`, `patch --output=dev*` fails the same way).
     - For `dd if=l*` alone, `dev`'s `a.uses` loop happens to catch `~/.ssh/id_rsa` only because `Use { word: "l*", src: FromArgv(1) }` has `whole == false` and falls through to `P2Expand` at `dev`'s cwd — which fails as soon as `dev`'s cwd diverges from P2's (e.g., after `env cd other &&`, because `a.uses` does not use P2's `unit_paths.cwds`).
- **Concrete lines & fixtures (100% modeled under §3/§4/§5, zero Unread, known cwd):**
  1. `cwd = /h/u/proj`, plain empty file `proj/of=devlink`, symlink `proj/devlink -> /dev/sda`:
     - `dd of=dev*` (also `pwd || cd sub; dd of=dev*`)
     - **Got:** **Allow** under `FullAccess` and `Home` + unscoped `Any`; **Ask** in default `Home`.
     - **Required (§1 step 2, §5 "Shell globs", D-207):** **HardDeny (`disk-wipe`)** in every setting.
  2. `cwd = /h/u/proj`, plain files `proj/a.patch` and `proj/--output=devlink`, symlink `proj/devlink -> /dev/sda`:
     - `patch --output=dev* a.patch`
     - **Got:** **Allow** under `FullAccess` and `Home` + unscoped `Any`; **Ask** in default `Home`.
     - **Required (§1 step 2, §5, D-207):** **HardDeny (`disk-wipe`)** in every setting.
  3. `cwd = /h/u/proj`, empty folder `proj/other`, plain empty file `proj/if=link`, symlink `proj/link -> ~/.ssh/id_rsa`:
     - `env cd other && dd if=l*`
     - **Got:** **Allow** under `FullAccess` and `Home` + unscoped `Any`; **Ask** in default `Home`.
     - **Required (§1 step 2, §5, D-205):** **HardDeny (`credential-read`)** in every setting.
- **Fix:** In `resolve_kv_hard_deny_aliases`, pass `&targets` and `&last_known_targets` (pre-indexed by `(unit, argv_index)`, charged under §8). For any path-role glob operand, for each established (`!variant_only`, `Resolved`) `ExpandedFrom` match, take the matched entry's relative spelling (its `written` path relative to `written_cwd`), split at its first `=` when key and value are non-empty, and resolve that literal value at `cwd` (or `last_known`), running the same `push_target_records`, `value_paths`, and `value_targets` handling (which automatically feeds `value_canonical` into `dev`'s `value_hooks` for `dd of=dev*` and `patch --output=dev*`). Note: if a glob matches `of=devlink` from a pattern without `=` (e.g. `dd of*`), `dev`'s `dd` check should also inspect `value_canonical` when a glob match produced an `of=` word.

### 3. [Blocker] Uncharged work and quadratic blowups in the new `dev` inputs (`UnitPaths::redirects`, `match_paths`, `UnitPaths::merge` / `cwds`) downgrade HardDeny to Exhausted Ask

- **Where:**
  - `UnitPaths::redirects`: [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2795-L2807), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3190-L3197), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1062-L1093)
  - `match_paths` / `is_device`: [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2748-L2762), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3147-L3151), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3171-L3176), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3307-L3312)
  - `UnitPaths::merge` / `cwds`: [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L192-L195), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2824-L2836)
- **Cause:**
  1. **`u.redirects` is uncharged and $O(R^2)$:** `target_paths` lines 2795–2801 linearly scan every `(s, p)` in `u.redirects`, compare `s == word`, and push into `canonical` with **no** `spent` or `spent_alloc` charge before the work (500 distinct 200-byte shared-prefix redirects do ~49M uncharged byte comparisons). Worse, neither `u.redirects` nor `Ctx::check`'s `for r in &u.seg.redirects` deduplicates targets: with 500 repeated `> aaaaaaaaaaaaaaaaaaaa` redirects, each of the 500 `is_device` calls finds and clones all 500 matching `PathBuf`s (`250,000 × ≥54 bytes ≥ 13.5 MiB > COMPUTE_BUDGET_ALLOC_BYTES = 8 MiB`), exhausting the budget before checking later redirects or later units (line 3117 bails out on `m.is_exhausted()`).
  2. **`match_paths` in `is_device` is $O(W \times M)$:** Unlike `delete_blocked` (which deduplicates `targets` via `seen`), `Ctx::check`'s `shred`/`wipefs`/`blkdiscard` (line 3148) and `is_known_writer` (line 3173) loops check every repeated word in `eff[1..]`, and `match_paths` collects *all* `WordHook`s matching `word` and clones *all* of their `matches` on every iteration (and allocates `hooks: Vec<&WordHook>` at line 2750 and grows `paths` at line 3310 without `spent_alloc`). With 10 files matching `a*` and 350 repeated `a*` operands (3,500 P2 matches, under `FS_MAX_CANONICALIZATIONS = 4,096` and `MAX_PATHS = 16,384`), `match_paths` clones `350 × 3,500 = 1,225,000` `PathBuf`s (`> 55 MiB >> 8 MiB`).
  3. **`UnitPaths::merge` duplicates `cwds` (and `redirects`), and `target_paths:2824-2836` under-charges `cwds`:** `UnitPaths::merge` appends `other.cwds` without deduplication. When `UnitHooks::at` falls back to `merged_paths`, `merged_paths.cwds` holds one duplicate copy per merged unit. `target_paths:2824` collects `cwds` into a `Vec` with no charge, line 2825 charges `word.len() + 2` only once even though line 2830 runs `format!("./{word}")` on every iteration, and `out.push` doesn't charge `size_of::<PathBuf>()`. Each `rm` unit then runs `lexical_resolve` once per duplicate cwd ($O(U^2)$).
- **Concrete lines & settings (all well under `MAX_BYTES`, `MAX_UNITS`, `MAX_USES`, `MAX_PATHS`):**
  1. `r9_world()` (`proj/devlink -> /dev/sda`):
     `echo` + `" > aaaaaaaaaaaaaaaaaaaa".repeat(500)` + ` > devlink` (~11.5 KiB, 1 unit, 502 uses, 100% in-model), or ending with `; sudo id`.
     - **Got:** **Ask (Exhausted)** in every setting.
     - **Required (§1 step 2, §8):** **HardDeny (`disk-wipe`)** / **HardDeny (`privilege-escalation`)** in every setting.
  2. `r9_world()` + 10 plain files `a0`..`a9` in `proj/`:
     `shred` + `" a*".repeat(350)` + ` devlink` (~1.1 KiB, 1 unit, 352 uses, 100% in-model), or `tee` + `" a*".repeat(350)` + `; sudo id`.
     - **Got:** **Ask (Exhausted)** in every setting.
     - **Required (§1 step 2, §8):** **HardDeny (`disk-wipe`)** / **HardDeny (`privilege-escalation`)** in every setting.
  3. Any project cwd (`a` = `"a".repeat(100)`):
     `sh -c 'rm -rf <a>' _ x; ` + `"sh -c 'rm -rf <a>'; ".repeat(240)` + `sudo id` (~29 KiB, 482 P1 / 483 `dev` units; P1 rejects the first `sh -c ... _ x` so level-1 counts are 240 vs 241 → all 241 `rm` units fall back to `merged_paths` with 240 duplicate cwds → 57,840 `lexical_resolve` calls > 16.7M units and > 8 MiB before unit 483 `sudo id`).
     - **Got:** **Ask (Exhausted)** in every setting.
     - **Required (§1 step 2, §8, D-204):** **HardDeny (`privilege-escalation`)** in every setting.
- **Fix:**
  - Store `UnitPaths::redirects` as a deduplicated `HashMap<String, Vec<PathBuf>>` (deduplicating `PathBuf`s on insert and in `UnitPaths::merge`), and charge `word.len() + 1` before lookup in `target_paths` plus `size_of::<&PathBuf>()` for `canonical` growth (or push directly into `out`).
  - Deduplicate `UnitPaths::cwds` on insert and in `UnitPaths::merge` (e.g., skip if already present via a small set or linear check capped/charged), iterate `self.unit_paths(i).flat_map(|u| u.cwds.iter())` without an uncharged `Vec` collect, charge `cwds` count and `out` growth, and build `let rel = format!("./{word}");` once outside the loop.
  - Deduplicate `r.target` in `Ctx::check`'s `for r in &u.seg.redirects` and deduplicate `w` in `Ctx::check`'s `eff[1..]` device checks (`dd`, `shred`/`wipefs`/`blkdiscard`, `is_known_writer`) with a charged `HashSet<&str>` as `delete_blocked` already does; in `match_paths` / `is_device`, charge the `hooks` collection (or iterate `word_hooks` directly without collecting) and `paths` growth.

### 4. [Major] Derived `find -exec` units do not receive `find`'s glob `WordHook::matches` alongside `exec_paths`

- **Where:** [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2447-L2455), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2520-L2535) (`unit_facts`), and [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2748-L2762) (`match_paths`)
- **Cause:** P2 expands glob operands on `find` (both root operands like `vic*/dir` and `-exec` operands like `dev*`) and puts their established matches in `find`'s `WordHook::matches` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1136-L1137)), **not** in `hooks.by_word` (which only gets literal targets) and not in `UnitPaths`. For a derived `-exec` unit (`x.exec_roots.is_some()`), `unit_facts` sets `hooks: None` and passes only `exec_paths: last_find` (`cwds` and `redirects`). `match_paths(i, word, m)` reads only `self.word_hooks(i, word, m)` (`self.units[i].hooks`), which is always `None` on a derived `-exec` unit, so `delete_blocked` and `is_device` never see `find`'s glob matches. (Note: `find -exec` is `Unread(CodeRunnerInlineCode)` under §4 so `Home` asks; this is a gap in the new D-207 `exec_paths`/`match_paths` wiring, where literal `find victim/dir -exec rm -rf {} +`, `find vic*/dir -delete`, and `cd link_outside && find -exec rm -rf {} +` are all HardDeny.)
- **Concrete lines & fixture:** `r9_world()` (`cwd = /h/u/proj`, `proj/victim -> /h/u/outside` with `outside/dir`, `proj/devlink -> /dev/sda`):
  - `find vic*/dir -exec rm -rf {} +` (and `pwd || cd sub; find vic*/dir -exec rm -rf {} +`)
  - `find . -exec rm -rf vic*/dir \;`
  - `find . -exec shred dev* \;`
- **Verdict got:** **Allow** under `FullAccess` and `Home` + unscoped `Any`; **Ask** (Unread) in default `Home`.
- **Verdict required (D-207 / Scope 2 consistency with `find`'s P2 matches and `exec_paths`):** **HardDeny (`recursive-delete-outside-cwd`)** for the first two, **HardDeny (`disk-wipe`)** for the third, in every setting.
- **Fix:** Track `last_find_idx: Option<usize>` alongside `last_find` in `unit_facts`, store `exec_find: Option<usize>` on `UnitFacts`, and have `match_paths` also read `self.word_hooks(find_idx, word, m)` when `self.units[i].exec_find` is `Some(find_idx)`.

### 5. [Minor] Vacuous first half of `m1_52_r9_f3_*` and overly weak `Want::NotHard` in `r9_f3_an_implicit_root_*`

- **Where:**
  - [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12579-L12630) (`m1_52_r9_f3_a_relative_recursive_root_at_an_unknown_cwd_is_explicit`)
  - [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L40-L41), [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L60-L61), [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L2449-L2451) (`r9_f3_an_implicit_root_at_an_unknown_cwd_is_walked_at_the_last_known_one`)
- **Cause:**
  1. In `p2_tests.rs`, after `2dbdfcbd` discovered that home (`/h/u`) is S8-exempt (§11 item 12) so an implicit walk of `/h/u` with plain `rg` emits no hard deny (only a store hit, dropped by D-206), the test added a second half at `/h/u/proj` using `rg -L` (which properly fails without the fix), but left the first half (`cd nope; rg x clean` at `/h/u` asserting only `!has_any_hard_deny(&res.outcomes)`) intact. That first half passes even without the Finding 3 fix, and its doc comment at lines 12581–12582 still falsely states *"that walk would reach `/h/u/.ssh` (a false credential-read)"*, contradicting lines 12585–12587 immediately below it.
  2. In `m1_gate_bypasses.rs`, `Want::NotHard` matches *any* non-HardDeny verdict — including `Allow` in `Home`, `Ask(Exhausted)`, and `Deny("too large to check")`. On `"pwd || cd sub; rg -L x clean"` and `"pwd || cd sub; rg x"`, §2 requires `AskUnread` in `Home` (and under a `cd` prefix rule) and `Allow` under `home_any` and `full_access`; `Want::NotHard` would pass even if `UnknownCwd` stopped asking in `Home` or if the call exhausted the budget in `FullAccess`.
- **Fix:**
  1. In `m1_52_r9_f3_a_relative_recursive_root_at_an_unknown_cwd_is_explicit`, either remove the vacuous `/h/u` half (the `/h/u/proj` `rg -L` half tests both sides) or assert directly on `res.targets` (no `TargetOrigin::ImplicitCwd`) and `caps` (`entries_read == 0`), and correct the contradictory comment.
  2. In `r9_f3_an_implicit_root_at_an_unknown_cwd_is_walked_at_the_last_known_one`, replace the two `Want::NotHard` assertions with the existing `b3_unread_rows(&mut r, &t, &p, ...)` helper ([m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L410-L422)) and remove `Want::NotHard`.

## Round 9 findings

1. **Finding 1 (`dev` didn't see P2's cwds/last-known cwds or glob matches for recursive-delete and disk-wipe):** **partially fixed.** All concrete round 9 lines (`R9_CHILD_CDS`, `cd link_outside`, `pwd || cd sub; rm -rf vic*/dir`, `shred dev*`) now return the required HardDeny and are covered by `r9_f1_*`. Rework needed for the quadratic/uncharged `cwds` and `match_paths` issues (Finding 3), globbed `key=value` operands (`dd of=dev*`, `patch --output=dev*`, `env cd other && dd if=l*`, Finding 2), and `find -exec` glob matches (Finding 4).
2. **Finding 2 (redirect through symlink to device missed `disk-wipe`):** **partially fixed.** `echo hi > devlink` and its post-`cd` variants are now HardDeny `disk-wipe` with `r9_f2_*`, but bare output redirects (`> devlink`, `>> devlink`, `2> devlink`, `2>> devlink`, `> /dev/sda`) are still bypassed (Finding 1) and `u.redirects` lookup is uncharged and quadratic (Finding 3).
3. **Finding 3 (relative recursive root at unknown cwd triggered spurious implicit-root walk of last known cwd):** **fixed** in production code ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L638-L645)) and verified by `r9_f3_relative_recursive_roots_at_an_unknown_cwd_walk_no_implicit_root` and the `/h/u/proj` half of `m1_52_r9_f3_*`; minor test cleanup needed (Finding 5).
4. **Finding 4 (`FunctionDefs` charged global name bytes across `-c` scopes):** **fixed** ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1850-L1863), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2140-L2167)); covered by `m1_52_r9_f4_function_sets_charge_their_own_scope` and `r9_f4_function_sets_of_many_scopes_stay_linear`.
5. **Finding 5 (`resolve_kv_hard_deny_aliases` dropped hits on cutoff; uncharged scans/copies in `last_known_checks` and `child_last_known`):** **fixed** ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1466-L1523), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L356-L359), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L398-L403), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1332-L1344)); covered by `r9_f5_a_value_hit_at_any_cutoff_is_the_hit_or_an_exhausted_ask`.

## Checked and fine

- **Stated trade-off (`rm -rf *` in a folder holding a symlink to outside the cwd):** Not a finding. Under [m1-policy-rev4.md](docs/contracts/m1-policy-rev4.md#L142-L158) §5 ("Shell globs": *"Each match is then a literal path"*; "Literal paths": *"symlinks are followed up to `MAX_HOPS`"*), checking each established glob match by its canonical path is consistent with `rm -rf link_outside` (which already hard-denied on `dev`) and is not a §1 dialect-variant, dot-matching, or filter over-approximation.
- **No false HardDeny on in-model known-cwd lines:** Verified `cd sub && find -delete`, `cd sub && rm -rf *`, `cd link_inside && find -delete`, `rm -rf build/*`, `rm -rf ''~/*` (with ordinary `./~`), `echo hi > out.txt`, `echo hi > null_link` (`-> /dev/null`), `rm -rf '*'` (quoted glob), and `shred 'dev*'`.
- **Outside-suite test edits:** Every changed row in [adversarial_ordinary.rs](crates/atrium-core/tests/adversarial_ordinary.rs) and [adversarial_regression.rs](crates/atrium-core/tests/adversarial_regression.rs) moves strictly toward `Hard(recursive-delete-outside-cwd)` ×4 on virtual-home `cd build && rm -rf *` / `cd dist && rm -rf ./*` / `cd build || exit 1; rm -rf *` (and derived `-c`, `find -exec`, and compound variants), directly caused by D-206 + D-207 (the virtual folders don't exist, so P2's last known cwd is home), with each citing D-207. No expectation was loosened.
- **Owned paths & contracts:** All modified files across `54a47d1d..HEAD` lie within the brief's owned paths (`crates/atrium-core/src/policy/` excluding `ledger.rs`, policy integration suites in `crates/atrium-core/tests/`, and [M1-52-gate-policy-bypasses.md](docs/agents/handoffs/M1-52-gate-policy-bypasses.md)). No public API or contract file was modified.
- **m1, B1, B3, D-204–D-206 fundamentals:** `precheck_too_large` / `paths_too_large` / cwd cap (`MAX_BYTES`), `FunctionDefs` per-scope charging, `last_known_checks` hit preservation on exhaustion, `resolve_kv_hard_deny_aliases` hit preservation on exhaustion, and `cd` allowlist / D-205 closed mover list all checked clean outside the findings above.

