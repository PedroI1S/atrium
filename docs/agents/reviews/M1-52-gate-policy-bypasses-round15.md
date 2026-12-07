Saved by the orchestrator from `.orchestration/logs/M1-52-review15-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `56d5783a`. Before the review, the orchestrator's verification on a merge with `dev` (`1f392017`) passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1338 passed / 0 failed; policy suites as fast as `dev`. Scoped to the round 14 diff. Round 15 rework follows under D-120.

> **Security escalation (Blocker — Finding 1):** The round 14 fallback map `Hooks::wrapped_by_eff` introduces new `Allow` bypasses (under `FullAccess` and unscoped `Any` Allow rules) and `Ask` downgrades (in `Home`) for both `recursive-delete-outside-cwd` (`command rm -rf ''~/outside; X=1 env rm -rf ~/outside`, `command rm -rf ''~/outside; eval 'env rm -rf ~/outside'`) and `credential-read` (`command cat '~/.npmr?'; eval 'env cat ~/.npmr?'`), all of which were `HardDeny` on `d439d186`.

# M1-52 review, round 15 (Neon)

## Verdict

**request changes** (1 blocker, 1 major, 1 minor in `git diff d439d186..HEAD`, commit `56d5783a`).

## Findings

### 1. Blocker — `wrapped_by_eff` lets an unrelated or derived wrapped unit steal suppressing provenance (`tilde_literal`, `quoted`) and bypass `recursive-delete-outside-cwd` and `credential-read`

- **Location:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1293-L1310), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2645-L2656), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2714-L2733)
- **Cause:** `command_hooks` inserts every P1-unwrapped unit's full `WordHook`s — including the **suppressing** provenance fields (`tilde_literal`, `quoted`, `non_path`, `expanded`) — into `Hooks::wrapped_by_eff` keyed only by effective argv. In `dev`, `lookup_argv` sends **any** unwrapped `dev` unit whose whole `seg.argv` misses `hooks.units` to `hooks.wrapped_by_eff[eff]`, even when the miss came from a different unit P1 did not unwrap (a leading assignment `X=1` stripped from `dev`'s `seg.argv` at [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1384-L1392), an `eval`/`echo … | sh`/`zsh -c`/`find -exec` derived unit, or `"/usr/\<newline>bin/env" -i`). When `u.at(x.level, k, count)` returns `None` (e.g. a depth-1 derived unit reading a depth-0 entry), `unit_facts` falls back to `u.merged`, handing the benign earlier wrapped unit's suppressing flags to the dangerous unit.
- **Concrete lines, settings, and verdicts:**
  1. **`recursive-delete-outside-cwd` bypass (`tilde_literal` poisoning):**
     - Line: `command rm -rf ''~/outside; X=1 env rm -rf ~/outside` (session cwd `proj`, `$HOME/outside` outside `proj`; the same bypass holds for `command rm -rf ''~/; eval 'env rm -rf ~/'`, `command rm -rf ''~/outside; find . -exec env rm -rf ~/outside \;`, and `command rm -rf ''~/outside; "/usr/\<newline>bin/env" -i rm -rf ~/outside`).
     - Trace: Unit 0 (`command rm -rf ''~/outside`) inserts `["rm", "-rf", "~/outside"]` with `words[2].tilde_literal = true` into `wrapped_by_eff`. Unit 1 (`X=1 env rm -rf ~/outside`) keeps `X=1` in P1's `unit.argv[0]` (so `pre` is empty and P1 keys it only under `["X=1", "env", "rm", "-rf", "~/outside"]` in `hooks.units`); P2 resolves `$HOME/outside` as an ordinary folder (no P2 hard deny; P2 does not check `recursive-delete-outside-cwd`). `dev` puts `X=1` in `seg.assignments`, leaving `seg.argv = ["env", "rm", "-rf", "~/outside"]`, `eff = ["rm", "-rf", "~/outside"]`. `lookup_argv` misses `hooks.units`, hits `wrapped_by_eff[["rm", "-rf", "~/outside"]]`, and attaches Unit 0's `tilde_literal = true` to Unit 1. In `delete_blocked` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3165)) and `target_paths_in` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3069), [L3117](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3117)), `tilde_readings` returns `(true, false)`, so `dev` resolves only `./~/outside` (inside `proj`) and skips `$HOME/outside`.
     - **Verdict got on `56d5783a`:** `Allow` in `FullAccess` and in `Home` with an unscoped `Any` Allow rule; `Ask` (Unread) in default `Home`.
     - **Verdict required by contract (and returned on `d439d186`):** `HardDeny` (`recursive-delete-outside-cwd`) in every setting (§1 step 2, §2, D-204).
  2. **`credential-read` bypass (`quoted` glob poisoning):**
     - Line: `command cat '~/.npmr?'; eval 'env cat ~/.npmr?'` (any session cwd `proj`, with or without `~/.npmrc` on disk; the same bypass holds with `echo 'env cat ~/.npmr?' | sh`, `zsh -c 'env cat ~/.npmr?'`, or `find . -exec env cat ~/.npmr? \;`).
     - Trace: Unit 0 (`command cat '~/.npmr?'`) inserts `["cat", "~/.npmr?"]` with `words[1].quoted = [true; 8]` into `wrapped_by_eff` at depth 0; neither P2 (literal `proj/~/.npmr?`) nor `dev` (`WordGlob::Literal`; `raw_hit` does not match `~/.npmr?`) hits on Unit 0. Unit 1 (`eval 'env cat ~/.npmr?'`) is not parsed by P1/P2; `dev` lexes its payload at `level = 1` as `seg.argv = ["env", "cat", "~/.npmr?"]`, `eff = ["cat", "~/.npmr?"]`. `lookup_argv` hits `wrapped_by_eff[["cat", "~/.npmr?"]]`; `u.at(1, 0, 1)` returns `None` and falls back to `u.merged` (`quoted = [true; 8]`). `Ctx::check` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3312-L3317)) gets `WordGlob::Literal`, sets `globby = false`, and skips `glob_hit_folded` and `hooks.expand`.
     - **Verdict got on `56d5783a`:** `Allow` in `FullAccess` and in `Home` with an unscoped `Any` Allow rule; `Ask` (Unread) in default `Home`.
     - **Verdict required by contract (and returned on `d439d186`):** `HardDeny` (`credential-read`) in every setting (§1 step 2, §2, D-204).
- **Fix:** Store **only additive (blocking-only) P2 facts** in `Hooks::wrapped_by_eff`: copy `canonical`, `matches`, `value_of`, `value_flag`, `same_as`, and `UnitPaths` (`cwds`), while keeping `non_path: false`, `quoted: Vec::new()`, `tilde_literal: false`, and `expanded: false`. Combined with Finding 2's fix below (populating `wrapped_by_eff` only when a removed wrapper word has a P1-vs-`dev` double-quoted escape difference), `wrapped_by_eff` can never suppress any `dev` hard-deny check — even if the poisoning unit itself uses `"/usr/\<newline>bin/env"` — while still carrying all P2 facts needed by `r14_f1` (`dd`, `shred`, `patch`, `rm -rf`, `find -delete`).

---

### 2. Major — `wrapped_by_eff` adds a false `HardDeny` (`disk-wipe`) on a fully modeled line where the cwd stays known and correctly followed

- **Location:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1290-L1310), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2645-L2656)
- **Cause:** Because `command_hooks` populates `wrapped_by_eff` for **every** wrapped unit (including modeled units whose wrapper words P1 and `dev` spell identically), any modeled wrapped unit whose `seg.argv` differs between P1 and `dev` for an unrelated lexer reason falls back to `wrapped_by_eff` and inherits a different unit's `UnitPaths.cwds`. Specifically, on a quoted digit glued to `>` (`'2'>sda`), P1 keeps `'2'` in `argv` ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1225), [L2283](crates/atrium-core/src/policy/v4/lex.rs#L2283): `all_unquoted_digits` is `false`), whereas `dev` parses `'2'>sda` as fd `2` and drops `'2'` from `seg.argv` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1288-L1294)).
- **Concrete line, setting, and verdicts:**
  - Fixture: session cwd `proj`, directory `proj/sub` containing ordinary files `2` and `sda` (with `/dev` existing and enterable).
  - Line: `cd /dev && command cat; cd <proj>/sub && env cat '2'>sda`
  - Trace:
    - Every unit is within §3 and §4 (zero P1 or P3 Unread). `cat` is a known reader (`writes = false`, no write redirects), so `earlier_cd_writer` stays `None` and P2 follows both `cd /dev` and `cd <proj>/sub`.
    - Unit 1 (`command cat`) records `cwds = {"/dev"}` into `wrapped_by_eff[["cat"]]`.
    - Unit 3 (`env cat '2'>sda`) has P1 `argv = ["cat", "2"]` and write redirect `> sda` resolving to `<proj>/sub/sda` (Clear). In `dev`, `unit_cwd[3] = Known([<proj>/sub])` only (because `cd <proj>/sub &&` replaces `lv.cands` at [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L1333-L1335)), and `'2'>sda` yields `seg.argv = ["env", "cat"]`, `eff = ["cat"]`, redirect `2 > sda`.
    - `lookup_argv` misses `hooks.units[["env", "cat"]]`, hits `wrapped_by_eff[["cat"]]` (Unit 1), and attaches `cwds = {"/dev"}` to Unit 3.
    - `deny.rs` ([L3482](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3482) -> `target_paths_in` [L3094](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3094), [L3107](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3107)) resolves `"sda"` at `/dev` -> `/dev/sda` -> `disk-wipe`.
  - **Verdict got on `56d5783a`:** `HardDeny` (`disk-wipe`) in every setting (`Home`, Allow rules, `FullAccess`).
  - **Verdict required by contract (and returned on `d439d186`):** Clear — `Ask` in default `Home` (write redirect), `Allow` under `FullAccess` and under an unscoped `Any` Allow rule (or covering `cd`/`cat` Allow rules).
- **Fix:** Populate `wrapped_by_eff` only when a removed wrapper word in `u.removed_wrappers` actually contains a P1-vs-`dev` double-quoted escape/backtick difference — i.e., a byte in `(b'\\' | b'`')` with `ByteProvenance::DoubleQuoted` (in [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1025-L1042), modeled `\"`/`\\` get `ByteProvenance::Escaped`, so `DoubleQuoted` `\`/`\`` never occurs on any modeled §3 word). On every modeled line `wrapped_by_eff` stays empty (eliminating both the false `HardDeny` and the extra copy/charge on modeled wrapped units).

---

### 3. Minor (§8) — `write_redirect_paths` allocates uncharged heap memory on non-UTF-8 `canonical` paths (including on repeats)

- **Location:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1122-L1141)
- **Cause:** Replacing `path_of(canonical, budget)` with `let s = String::from_utf8_lossy(canonical);` at line 1125 removed the `charge_alloc` before `from_utf8_lossy`. P2's `read_link` ([resolve.rs](crates/atrium-core/src/policy/v4/paths/resolve.rs#L405-L413)) accepts arbitrary non-empty, non-NUL raw bytes on Unix / `FakeResolver` and preserves them in `TargetResolution::Resolved { canonical }`. When `canonical` is invalid UTF-8:
  1. Line 1125 allocates a `Cow::Owned(String)` of up to `3 * canonical.len()` bytes (each invalid byte becomes 3-byte `\u{FFFD}`) with **zero `charge_alloc`**, on **every** write redirect to that path — repeated paths included.
  2. Lines 1126 and 1133 charge `canonical.len() + 1` compute units while `contains`/`insert` hash `s.len()` bytes (up to `3 * canonical.len()`), and line 1134 charges `canonical.len() + 96` alloc bytes while `PathBuf::from(&*s)` allocates `s.len()` bytes (up to `3 * canonical.len()`).
- **Concrete line, setting, and verdicts:**
  - Fixture: `proj/bad` is a symlink on Linux (or in a `FakeResolver` test) whose target holds non-UTF-8 bytes (e.g. `b"/tmp/"` + 250 `0xff` bytes; `canonical.len() = 255`, `s.len() = 755`).
  - Line: `echo a > bad > bad …` (repeated write redirects to `bad`) in `FullAccess` under `evaluate_call_with_budget` with remaining allocation headroom smaller than the repeated `from_utf8_lossy` allocations (or `< 755` bytes right before `command_hooks`).
  - **Verdict got on `56d5783a`:** Line 1125 allocates `~755` bytes per redirect (up to `3 * canonical.len()`) without charging `budget.charge_alloc`; on repeated redirects after the first insert, the call can finish with `Allow` under `FullAccess` while making uncharged heap allocations on every repeat.
  - **Verdict required by contract (§8):** Every heap allocation charged by size before it is made; exceeding the allocation budget yields `Exhausted` -> `Ask` in every setting.
- **Fix:** Check `std::str::from_utf8(canonical)` first (keeping zero allocation on valid UTF-8); on `Err(_)`, charge `budget.charge_alloc(canonical.len().saturating_mul(3))` before calling `String::from_utf8_lossy(canonical)`. Then charge `s.len() as u64 + 1` before `contains`, and on insert charge `s.len() as u64 + 1` plus `(if matches!(s, Cow::Borrowed(_)) { s.len() } else { 0 }) + 96` alloc bytes and insert `PathBuf::from(s.into_owned())` (reusing the `Cow::Owned` buffer without a second copy).

## Round 14 findings

1. **Finding 1 (blocker, wrapped unit spelled otherwise loses P2's facts):** **Partially fixed / regressed.** The `r14_f1` lines (`"/usr/\<newline>bin/env"` with `dd`, `shred`, `patch`, `rm -rf`) now receive P2's facts and `HardDeny`, and plain units never read `wrapped_by_eff`. However, populating `wrapped_by_eff` with suppressing provenance for all wrapped units introduces Findings 1 and 2 above.
2. **Finding 2 (minor, §8, `write_redirect_paths` as charged `HashSet`):** **Not fully fixed.** Converted to `HashSet<PathBuf>` and zero-alloc on repeated valid-UTF-8 paths, but leaves the uncharged `String::from_utf8_lossy` allocation and `canonical.len()` vs `s.len()` undercharge on non-UTF-8 paths (Finding 3 above).
3. **Finding 3 (minor, §8, `reserve_exact` before wrapper `extend`s):** **Fixed.** `full.reserve_exact(argv.len())` and `full_words.reserve_exact(words.len())` ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1326-L1329)) run directly after the matching `(n + argv.len()) * (size_of::<String>() + size_of::<WordHook>())` allocation charge.

## Checked and fine

- **Plain units isolated from `wrapped_by_eff`:** In `lookup_argv` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2645-L2658)), `wrapped_by_eff` is only consulted inside `if x.seg.argv != x.eff`, so a plain unit (`seg.argv == eff`) never reads `wrapped_by_eff`.
- **Separate occurrence counts:** `total` and `seen` in `unit_facts` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2681-L2733)) key on `(fallback, argv, x.level)` with the same tuple size (24-byte key, 8-byte value) as before, keeping fallback counts separate from `units`' 1:1 counts (`r13_f2`).
- **`same_as` indices and `k0` alignment:** `wrapped_by_eff` receives `words` before `same_as` is shifted by `n = pre.len()`, matching `k0 = x.seg.argv.len() - x.eff.len()` in `use_hook`, `word_hooks`, and `eff_hook`.
- **`wrapped_by_eff` copy and lookup charging:** Both the `command_hooks` copy/insert charges ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1293-L1308)) and the `lookup_argv` fallback hashing charge ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2650)) are charged before the work and allocations they cover; when `command_hooks` exhausts budget, `dev::check_command` is skipped ([evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L790)), so `hooks.units.is_empty()` cannot hide a populated `wrapped_by_eff`.
- **`r14_f1` test coverage:** [m1_gate_bypasses.rs](crates/atrium-core/tests/m1_gate_bypasses.rs#L3170-L3196) exercises a real backslash-newline byte inside double quotes across `dd`, `shred`, `patch`, and `rm -rf` in all four settings via `d206_hard_rows`.

