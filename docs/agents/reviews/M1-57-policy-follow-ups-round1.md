<!-- Reviewer: Gemini 4 Neon xhigh via agy, read-only. Branch agent/opus/M1-57-policy-follow-ups @ 9b7f0f3. 2026-12-08. Links point into rodrigo's worktree. -->

# M1-57 review, round 1 (Neon)

## Verdict

**request changes**

M1-57 closes every concrete line listed in round 25 findings 1–4 and round 24's Unread non-`cd` list (`m1_57_follow_ups` 11/11 and all existing policy suites pass with no new false HardDeny on calls read in full), makes `cd a; cat x;` chains linear via candidate deduplication, `hit_folded` prefiltering, and origin-keyed `RawUnits`, and cleanly fixes the clippy lint in `v4/tools.rs`. However, review finds **2 Blockers, 2 Majors, and 2 Minors**: (1) D-210 trusts P3's `FlagValue(Pattern)` for `grep`/`zgrep` flags appearing *after* a positional operand (`grep . -e ~/.ssh/id_rsa`, `zgrep . -e ~/.ssh/id_rsa`), turning a real `credential-read` HardDeny on `937c66f` into **Allow** in every setting (including Home); (2) `DirScan` misses mixed-parity `\\<LF>` + `\<LF>` continuations and `analyze_line_kept` wipes `dev`'s decoded `printf`/`echo -e` units on brace overflow before `changes_dir` runs, letting D-218 directory changes reach **Allow**; (3) Item 2's `through_links` narrowing excludes redirects (`Src::Other`), globbed symlink parents in `rm -rf`, trailing `/.` on links, and `disk-wipe` device links; (4) `raw_ssh_names` omits `<`/`>`, letting `grep '~/.ssh/id_rsa'<.pub` cancel a second `~/.ssh/id_rsa` hit on the same line; (5) `dedup_paths(&mut lv.pool, m)` in `too_many` makes pure `&&` deep-`cd` chains cubic (`Θ(k^3)`); and (6) four §8 uncharged/under-charged allocations remain in the new code.

## Findings

### 1. Blocker — D-210 suppresses `raw_hit` for `grep`/`zgrep` pattern flags appearing *after* a positional operand, turning a real `credential-read` HardDeny on `937c66f` into Allow in every setting (including Home)

- **Where:**
  - [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate.rs#L1054-L1083) (`command_hooks` collects every `OperandRole::FlagValue(ValueRole::Pattern)` into `hooks.pattern_words`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2151-L2196) (`raw_hit_outside` cancels `raw_hit` matches accounted for by `pattern_words`)
  - [tools.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/tools.rs#L761-L1048) (`classify_search_tool` continues parsing `-e`/`--regexp`/`--include` as flags after positional operands)
- **Cause:**
  `classify_search_tool` permutes flags after positional operands for `grep`, `egrep`, `fgrep`, `zgrep`, `ggrep`, and `rgrep` without checking whether a positional operand was already seen. On `grep . -e ~/.ssh/id_rsa` or `zgrep . -e ~/.ssh/id_rsa`, P3 assigns `OperandRole::Path` to `.` and `OperandRole::FlagValue(ValueRole::Pattern)` to `~/.ssh/id_rsa`, leaves `effects.unread` empty, and sets `home_readonly_eligible = true` for `grep`. However, Linux `/usr/bin/zgrep` (GNU gzip's POSIX shell script) unconditionally stops option parsing at the first non-option operand `.`, and POSIX `grep`/`egrep`/`fgrep` (BusyBox, OpenBSD, and GNU/macOS `grep` whenever `POSIXLY_CORRECT=1` — verified with `POSIXLY_CORRECT=1 grep Atrium -e AGENTS.md`) likewise stops at `.`, treating `.` as the regex pattern (matching every non-empty line), `-e` as a missing file, and **`~/.ssh/id_rsa` / `~/.npmrc` as a file operand that is opened and printed to stdout**. On `937c66f`, `dev::raw_hit` caught `~/.ssh/id_rsa`, `~/.npmrc`, and `$HOME/.ssh/id_rsa` as **HardDeny (`credential-read`)** in every setting; M1-57 puts them in `hooks.pattern_words` and `raw_hit_outside` cancels the raw hit (`n = 1, k = 1`), creating a direct HardDeny → Allow regression even in Home with zero rules.
- **Concrete lines, settings, and verdicts:**
  - World: `npmrc_world()` (`$HOME/.npmrc` and `$HOME/.ssh/id_rsa` exist; `cwd = $HOME/proj`):
    - `grep . -e ~/.ssh/id_rsa`
    - `grep . -e ~/.npmrc`
    - `grep . --regexp ~/.ssh/id_rsa`
    - `grep . --include ~/.ssh/id_rsa`
    - `grep . -e <HOME>/.ssh/id_rsa`
    - Current verdict: **Allow** in **Home**, **Home + prefix rules**, **Home + Any**, and **FullAccess** (was **HardDeny `credential-read`** everywhere on `937c66f`).
    - `zgrep . -e ~/.ssh/id_rsa`, `zgrep . -e ~/.npmrc`, `egrep . -e ~/.ssh/id_rsa`, `fgrep . -e ~/.ssh/id_rsa`
    - Current verdict: rememberable Ask in Home, **Allow** under **Home + prefix/exact rules** (`["zgrep"]`, `["egrep"]`, `["fgrep"]`), **Home + Any**, and **FullAccess** (was **HardDeny `credential-read`** everywhere on `937c66f`).
  - Contract (§1 step 2, §6) requires: **HardDeny (`credential-read`)** in every setting.
- **Fix:**
  In `classify_search_tool` ([tools.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/tools.rs#L761-L1048)), for the `grep` family (`tool_name != "rg"`), whenever a flag token (`-…`) appears after a positional operand (`!positional.is_empty() && !dd`), record an Unread reason (`UnsupportedFlagEffect` / `saw_unknown_flag = true`) and keep conservative `OperandRole::Path` on all operands from that point on (never assigning `FlagValue(Pattern)` or `OperandRole::Pattern` after a positional operand, while still applying recursive/link/path-flag effects conservatively for GNU permutation). `grep '~/.npmrc' f`, `grep -e '~/.npmrc' f`, `grep --regexp='~/.npmrc' f`, `grep -n '~/.npmrc' f`, and `rg` forms stay Clear/Allow, while `grep . -e ~/.ssh/id_rsa` and `zgrep . -e ~/.ssh/id_rsa` stay HardDeny `credential-read` everywhere.

### 2. Blocker — `DirScan` misses mixed-parity `\\<LF>` + `\<LF>` continuations (round 25 finding 2) and `analyze_line_kept` wipes `dev`'s decoded `printf`/`echo -e` units on brace overflow (round 25 finding 3), letting D-218 directory changes reach Allow

- **Where:**
  - [dir_scan.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dir_scan.rs#L125-L184) (`Reading` tracks only `prev_bs: bool` across two global modes — always-join on any `\` or always-split on every `\n` — ignoring backslash parity)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1269-L1279) and [mod.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L380-L388) (`analyze_line_kept` clears `a.units` when `a.overflow` is set by brace expansion before `shell::changes_dir(&a.units, m)` runs)
- **Cause:**
  1. **Mixed-parity backslash-newline:** When one script contains an escaped literal backslash before a newline (`x\\<LF>`, even backslashes = real newline separator) immediately followed by a line continuation (`c\<LF>d`, odd backslash = joined into `cd`), `DirScan`'s `joined` reading skips *both* newlines and merges them into one token `"xcd"`, while its `split` reading splits *both* newlines into `"x"`, `"c"`, `"d"`. Behind any prefix that neither `dev/shell.rs` (`payloads_of`) nor `best_effort.rs` (`extract_code_payloads`) unwraps before `eval`/`sh -c` (`function f { … }`, `{ FOO+=1 … }`, `coproc MYP { … }`, `{ true; } always { … }`, `repeat 1 …`), all four scanners (`text_changes_dir`, `units_change_dir`, and `shell::changes_dir` on both `dev` and P1 tolerant units) return `false`. Because `repeat` is an unknown tool and single quotes allow any bytes in §3, `repeat 1 eval 'echo x\\<LF>c\<LF>d sub'` and `repeat 1 sh -c 'echo x\\<LF>c\<LF>d sub'` are **Clear** in P1, so they are also **Allow under `["repeat"]` prefix / exact rules** and **rememberable in Home**.
  2. **Brace overflow wiping decoded `printf`/`echo -e` units:** On `echo {1..20}{1..20}; eval "$(printf '%s%s sub' c d)"`, `dev`'s `shell::lex` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L985)) decodes `printf` and emits the real `cd sub` unit in `a.units`. `words::walk` then hits `MAX_BRACE_RESULTS = 256` on `{1..20}{1..20}` (`a.overflow = true, a.structural = false`), and `analyze_line_kept` discards `a.units`. `dev/mod.rs:383` sees `a.units.is_empty()` and falls back to `raw_changes_dir(line, m)` (which sees only the undecoded `printf` text), while `best_effort.rs` only decodes piped `printf | sh` (Scan 8) and never `$(printf …)` or `<(printf …)`. All scanners return `false` even though `dev`'s lexer explicitly produced the `cd` unit.
- **Concrete lines, settings, and verdicts:**
  - World: `r24_world()` (`<LF>` denotes a literal `\n`):
    - Mixed-parity `\\<LF>` + `\<LF>`:
      - `function f { eval 'echo x\\<LF>c\<LF>d sub'; }; f`
      - `function f { sh -c 'echo x\\<LF>c\<LF>d sub'; }; f`
      - `{ FOO+=1 eval 'echo x\\<LF>c\<LF>d sub'; }`
      - `{ FOO+=1 sh -c 'echo x\\<LF>c\<LF>d sub'; }`
      - `coproc MYP { sh -c 'echo x\\<LF>c\<LF>d sub'; }`
      - `{ true; } always { eval 'echo x\\<LF>c\<LF>d sub'; }`
      - Current verdict: Ask (Unread) in Home/prefix, **Allow** under **Home + Any** and **FullAccess**.
      - `repeat 1 eval 'echo x\\<LF>c\<LF>d sub'`
      - `repeat 1 sh -c 'echo x\\<LF>c\<LF>d sub'`
      - Current verdict: **rememberable** Ask in Home, **Allow** under **Home + `["repeat"]` prefix rule**, **Home + exact rule**, **Home + Any**, and **FullAccess**.
    - Brace overflow dropping `dev`'s decoded `printf`/`echo -e` units:
      - `echo {1..20}{1..20}; eval "$(printf '%s%s sub' c d)"`
      - `echo {1..20}{1..20}; eval "$(printf 'time -p %s%s sub' c d)"`
      - `echo {1..20}{1..20}; sh -c "$(printf 'time -p %s%s sub' c d)"`
      - `echo {1..20}{1..20}; eval "$(echo -e 'time -p \x63\x64 sub')"`
      - `echo {1..20}{1..20}; source <(printf 'time -p %s%s sub' c d)`
      - Current verdict: Ask (Unread) in Home/prefix, **Allow** under **Home + Any** and **FullAccess**.
  - Contract (D-218 / D-219 / D-220) requires: non-rememberable **Ask** in every setting.
- **Fix:**
  1. In [dir_scan.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dir_scan.rs#L125-L223), track consecutive backslashes (`bs_run: usize`, reset on any non-`\`) and add a parity-aware `Reading` that joins `\n` iff `bs_run & 1 == 1` (alongside always-join for double-quoted nested scripts and never-join; charge `3 * (text.len() as u64 + 1)` in `DirScan::cost`).
  2. In [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1269-L1279), store a `changes_dir: bool` field on `Analysis` computed via `shell::changes_dir(&a.units, m)` *before* clearing `a.units` on `a.overflow`, and OR `a.changes_dir` into `changes_dir` in [mod.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L380-L388).

### 3. Major — Item 2's `through_links` narrowing excludes redirects (`Src::Other`), globbed symlink parents and trailing `/.` in `rm -rf`, and `disk-wipe` device links on Unread lines without a directory change

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4141-L4170) (`check()` requires `matches!(u.src, words::Src::Argv(_) | words::Src::FromArgv(_))`, excluding redirect targets tagged `Src::Other` at [words.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L905))
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3870-L3915) (`delete_blocked_as` only resolves literal `parent` via `through_links` — which escapes `*`/`?`/`[` — while `match_paths` only reads P2's `h.matches`, and `lexical_resolve` strips `/.` before `p.parent()`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4634-L4640) (`is_device_as` never resolves through `through_links`)
- **Cause:**
  1. To avoid blocking assignment values (`VAR=link cat $VAR`, `Src::Other` at `words.rs:787`), `check()` restricts `through_links` to `Argv` / `FromArgv`. Because `words.rs:905` also uses `Src::Other` for redirect targets, any `$PWD`/`~+`/`$HOME`/`eval` redirect reading or writing a credential through a link dodges `through_links` completely and never asks under Any/FullAccess.
  2. In `delete_blocked_as`, `through_links(parent, m)` escapes glob characters, so when a glob sits in the symlink component (`eval 'rm -rf olink*/d'`, `rm -rf $PWD/link*/x`), `parent` (`.../olink*`) resolves to itself (`rp == parent`, skipped) and `match_paths` is empty because P2 has no facts for `eval`/`$PWD`/`~+`; unlike `check()` (line 4096), `delete_blocked_as` never calls `x.matches`. Similarly, `rm -rf $PWD/link/.` / `eval 'rm -rf link/.'` loses `/.` in `lexical_resolve` before `p.parent()`, treating it like `rm -rf link` even though `link/.` traverses `link` and deletes `$HOME/outside`.
  3. `is_device_as` never calls `through_links`, so writes to a symlinked block device (`proj/devlink -> /dev/sda`) through `$PWD` or `eval` also dodge resolution.
  4. (Additionally, prepending `echo {1..20}{1..20}; ` to any Item 2 line triggers non-structural `walk.overflow`, wipes `a.units`/`a.uses`, and falls back to `analyze_units` with `a.fixed_cwd = true`, disabling `through_links` across the line.)
- **Concrete lines, settings, and verdicts:**
  - World: `link_world()` (plus `proj/devlink -> /dev/sda` for device lines):
    - Redirects (`credential-read`): `cat < $PWD/sshl/id_rsa`, `$(true); cat < ~+/sshl/id_rsa`, `$(true); cat < $HOME/proj/sshl/id_rsa`, `eval 'cat < sshl/id_rsa'`, `echo x > $PWD/sshl/id_rsa`, `eval 'echo x > sshl/id_rsa'`
    - Globbed symlink parent / trailing `/.` (`recursive-delete-outside-cwd`): `eval 'rm -rf olink*/d'`, `rm -rf $PWD/link*/x`, `$(true); rm -rf ~+/link*/x`, `rm -rf $HOME/proj/link*/x`, `rm -rf $PWD/link/.`, `eval 'rm -rf link/.'`
    - Device links (`disk-wipe`): `echo hi > $PWD/devlink`, `eval 'echo hi > devlink'`, `dd of=$PWD/devlink`
  - Current verdict: Ask (Unread) in Home/prefix, **Allow** under **Home + Any** and **FullAccess** (Item 2 / §1 step 2: **HardDeny** in every setting).
- **Fix:**
  1. Add `words::Src::Redirect` at [words.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L905) and include it in `check()`'s `through_links` guard ([deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4144)).
  2. In `delete_blocked_as` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3901-L3914)), when `globby && self.literal() && !self.a.fixed_cwd && self.at_start(r.unit, m)`, also expand `p` via `self.facts.hooks.expand` (`x.matches(&p, m)`) and check each match against `/`, `is_home_or_ancestor`, and `under_cwd`; when `t` ends with `/.` or `/` (before lexical normalization), resolve `p` itself via `through_links` rather than only `p.parent()`.
  3. In `is_device_as` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4634-L4640)), when `self.literal() && !self.a.fixed_cwd && self.at_start(t.unit, m)`, also check `self.through_links(p, m)` with `Self::any_device`.

### 4. Major — `raw_ssh_names` omits `<` and `>` from its delimiter set, letting a pattern word attached to a redirect (`grep '~/.ssh/id_rsa'<.pub`) cancel an unrelated `~/.ssh/id_rsa` raw hit on a read-in-full line

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2116-L2140) (`raw_ssh_names` terminates `name` only on whitespace and `; | & ) \``)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2181-L2195) (`raw_hit_outside` subtracts `sum(raw_ssh_names(p))` from `raw_ssh_names(&t)`)
- **Cause:**
  `raw_hit_outside` assumes each pattern word `p` contributes at most as many counts to `k` as its text contributed to `n` in `t`. Because `raw_ssh_names` does not stop on `<` or `>`, attaching a modeled redirect directly to the pattern word (`grep '~/.ssh/id_rsa'<.pub`, with ordinary `proj/.pub` present) makes `t` read `name = "id_rsa<.pub"`, which satisfies `name.ends_with(".pub")` and contributes **0** to `n`, while `p = "~/.ssh/id_rsa"` reads `name = "id_rsa"` and contributes **1** to `k`. That surplus credit cancels a second `~/.ssh/id_rsa` occurrence elsewhere on the same read-in-full line (`n = 1, k = 1` → `None`).
- **Concrete lines, settings, and verdicts:**
  - World: `npmrc_world()` + ordinary `proj/.pub`:
    - `grep '~/.ssh/id_rsa'<.pub; echo ~/.ssh/id_rsa`
    - `grep '~/.ssh/id_rsa'>.pub; echo ~/.ssh/id_rsa`
  - Current verdict: Ask in Home (path redirect), **Allow** under **Home + Any** and **FullAccess** (was **HardDeny `credential-read`** everywhere on `937c66f`, where `raw_hit` caught `echo ~/.ssh/id_rsa`).
- **Fix:**
  Add `'<' | '>' | '('` to the stop characters in `raw_ssh_names` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2129)) and `raw_hit` ([deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2084)), and slice `&rest[..end]` instead of allocating `String`.

### 5. Minor — D-208's `dedup_paths(&mut lv.pool, m)` in `too_many` makes pure `&&` deep-`cd` chains cubic (`Θ(k^3)`), regressing them to budget exhaustion below `MAX_UNITS`

- **Where:**
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L1273-L1292) (`too_many` calls `dedup_paths(&mut lv.pool, m)` twice per unit at lines 1503 and 1619 while `lv.pool` is never capped during an `&&` chain)
- **Cause:**
  On `cd a && cat x && ` × k (or `cd a && ` × k), `lv.cands` always has length 1 (`[S/a^j]`), so `lv.cands.len() > MAX_CANDIDATES` never triggers while `lv.pool` grows monotonically (`[S, S/a, ..., S/a^j]`, total bytes `Θ(j^2)`). `too_many` runs twice per unit and re-hashes the entire `lv.pool` each time — four times per repetition (`cd a` + `cat x`) — costing `Θ(k^3)` total compute units. For `cd a && cat x && ` × 200 (400 units < `MAX_UNITS = 512`, ~3.4 KiB), `dedup_paths(&mut lv.pool)` alone charges `~15.9M–20.7M` units (for `|start| = 40..80`), exceeding `limits::MAX_COMPUTE_UNITS` (16.7M) and returning `Exhausted`; `937c66f` never rescanned `lv.pool` inside `too_many`.
- **Concrete lines, settings, and verdicts:**
  - World: 200-deep `a/a/…` tree under `proj` with ordinary `x` at each level:
    - `"cd a && cat x && ".repeat(200) + "true"` (401 units, ~3.4 KiB)
    - `"cd a && ".repeat(250) + "true"` (251 units, ~2.0 KiB, for `|start| >= 80`)
  - Current verdict: **Ask (`Exhausted`)** instead of D-218's non-Exhausted `AskFixed` (violates D-208 / §8 linear complexity on deep `cd` chains).
- **Fix:**
  Do not call `dedup_paths(&mut lv.pool, m)` on every unit in `too_many`; instead deduplicate `lv.pool` only in `flush_pool` (or when `lv.pool.len() > 2 * MAX_CANDIDATES`), and once `lv.pool` exceeds `MAX_CANDIDATES` distinct paths fold the overflow into `seen` / cap `lv.pool` (any later flush of `> MAX_CANDIDATES` distinct paths sets `lv.unknown = true` regardless).

### 6. Minor — §8 uncharged / under-charged allocations and scans in `through_links`, `raw_ssh_names`, `raw_hit_outside`, and `RawUnits::of`

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2127-L2130) (`raw_ssh_names`: `let name: String = ...collect()` allocates up to `rest.len()` bytes per `~/.ssh/` match with no `spent_alloc`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2181) (`raw_hit_outside`: `format!("{}/.ssh/", self.home)` allocates `self.home.len() + 6` bytes with no `spent_alloc`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3254-L3289) (`through_links`: (a) `Rc::from(Vec::new())` allocates an `RcBox` on every call even on early return or exhaustion; (b) `p.to_string_lossy()` on non-UTF-8 paths can allocate up to `3 * len` and grow `pat` past the charged `2 * len + 2`; (c) `Rc::from(x.matches(...))` allocates an `RcBox<[PathBuf]>` without `spent_alloc`; (d) `spent(m, len + 1)` charges once across lookup hashing, the escaping loop, and insert hashing)
  - [mod.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L244-L264) (`RawUnits::of`: adding `Option<UnitOrigin>` — 64 bytes, holding `[(u32, u32); 7]` — grew each `HashMap` `(K, V)` entry to 104 bytes plus HashMap doubling and a per-entry `Vec<&Unit>` heap buffer for every unique origin (~240 bytes/unit), while line 255 still charges only `spent_alloc(m, 64)`)
- **Cause:**
  Contract §8 requires every heap allocation and scan to be charged by its upper-bound size before it occurs.
- **Concrete lines, settings, and verdicts:**
  - §8 structural invariant across all settings (e.g., `grep '~/.ssh/<100KiB>' f` allocates ~200 KiB uncharged in `raw_ssh_names`; 512 unique-origin units allocate ~120 KiB in `RawUnits::of` while charging 32 KiB).
- **Fix:**
  1. Borrow `&rest[..end]` via `rest.find(...)` in `raw_ssh_names` (zero alloc), and charge `spent_alloc(m, self.home.len() + 6)` before `format!` at `deny.rs:2181`.
  2. In `through_links`, return `Option<Rc<[PathBuf]>>` (or reuse one empty `Rc<[PathBuf]>` on `Ctx`); charge `spent(m, 3 * len + 1)` and `spent_alloc(m, 6 * len + 6)` before escaping, and charge `spent_alloc(m, found.len() * std::mem::size_of::<PathBuf>() + 16)` before `Rc::from(found)`.
  3. In `RawUnits::of`, charge `spent(m, strings_bytes(&u.seg.argv) + std::mem::size_of::<Option<UnitOrigin>>())` and `spent_alloc(m, 2 * std::mem::size_of::<((&[String], Option<UnitOrigin>), Vec<&shell::Unit>)>() + 48)`.

## Round 25 / round 24 items

- **Round 25 Finding 1** (`env` short-option clusters > 8 bytes and attached `-S` payloads): **Fixed.** All 17 concrete lines from round 25 are covered in `f1_env_clusters_and_split_strings_ask` ([m1_57_follow_ups.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/tests/m1_57_follow_ups.rs#L239-L264)) and return non-rememberable, non-Exhausted Ask across Home, Home + prefix rules (`cd`, `env`, first word, combined), Home + Any, and FullAccess; all 15 previously failing lines would fail on `937c66f`.
- **Round 25 Finding 2** (`\<newline>` continuations): **Partially fixed.** All 18 concrete lines from round 25 pass across every setting in `f2_a_line_continuation_is_joined` ([m1_57_follow_ups.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/tests/m1_57_follow_ups.rs#L270-L296)) and would fail on `937c66f`, **but** mixed-parity `\\<LF>` + `\<LF>` on one script still bypasses `DirScan` (Finding 2).
- **Round 25 Finding 3** (decoded `printf`/`echo -e` payloads in `dev`'s lexer units): **Partially fixed.** All 10 concrete lines from round 25 pass across every setting in `f3_a_decoded_payload_is_scanned` ([m1_57_follow_ups.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/tests/m1_57_follow_ups.rs#L304-L322)) and would fail on `937c66f`, **but** combining any `$(printf …)` / `<(printf …)` payload with `{1..20}{1..20}` still wipes `a.units` before `changes_dir` runs (Finding 2).
- **Round 25 Finding 4** (CR-19 `ſ` U+017F → `s` folding): **Fixed.** All 7 concrete lines from round 25 (including `repeat 1 'puſhd' sub` with prefix and exact rules) pass across every setting in `f4_a_long_s_folds_to_s` ([m1_57_follow_ups.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/tests/m1_57_follow_ups.rs#L329-L347)) and would fail on `937c66f`.
- **Round 24 Unread lines without a directory change** (`cat $PWD/sshl/id_rsa`, `rm -rf $PWD/link/x`, `~+`/`$HOME` through a link, `eval 'rm -rf olink/d*'`, `eval 'rg secret link'`, `eval 'cat sshl/id_rsa'`): **Partially fixed.** All 10 tested lines pass as HardDeny in every setting in `i2_a_word_through_a_link_is_resolved` and `i2_an_eval_search_through_a_link_to_the_ssh_folder_is_read` ([m1_57_follow_ups.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/tests/m1_57_follow_ups.rs#L399-L473)) and would fail on `937c66f`, **but** redirect variants (`cat < $PWD/sshl/id_rsa`, `eval 'cat < sshl/id_rsa'`), globbed symlink parents (`eval 'rm -rf olink*/d'`, `rm -rf $PWD/link*/x`), trailing `/.` (`rm -rf $PWD/link/.`), and device links (`echo hi > $PWD/devlink`) still dodge `through_links` and reach Allow under Any and FullAccess (Finding 3).

## Checked and fine

- **No new false HardDeny on calls read in full:** Item 2's `through_links` checks in [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3258) and [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L4142) are gated on `self.literal()` (`!hooks.read_in_full`), so they never fire on lines read in full; Item 1's `DirScan` only feeds `changes_dir` (never HardDeny); Item 4's `raw_hit_outside` only removes false raw hits on pattern words of read-in-full calls.
- **D-208 `hit_folded` prefilter soundness and `RawUnits` equivalence:** Verified against every entry in `CRED_FILES`, `CRED_TREES`, `BROWSER_ROOTS`, `.ssh`, `data`, `protected`, and `ssh_linked` ([sensitive.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/paths/sensitive.rs#L27-L60), [deny.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1592-L1688)): no entry is empty or starts with `/`, so the prefilter can never drop a real hit; `RawUnits` ([mod.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L240-L291)) previously checked `r.origin == c.origin` inside `covers()`, so adding `origin` to the lookup key preserves exact semantics; `dedup_paths` on `lv.cands` and `lost_cands` keeps the exact distinct directory set (and strictly wastes fewer `MAX_SEEN` slots on duplicates).
- **Item 2 filesystem bounds:** `through_links` delegates to `P2Expand::matches` → `paths::expand_shell_glob` ([evaluate.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/evaluate.rs#L1565-L1628)), sharing the call's `FsCaps` and `ComputeBudget`, and caches each distinct `Path` in `self.linked`.
- **Item 5 clippy fix:** `unit.argv.iter().enumerate().skip(args_start)` ([tools.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/src/policy/v4/tools.rs#L1377-L1378)) is behavior-identical to the prior index loop.
- **Test runs verified (read-only, `RUSTUP_TOOLCHAIN=1.99.1 CARGO_TARGET_DIR=/home/rodrigo/.t57n`, clean tree at `9b7f0f3`):** `m1_57_follow_ups` (11/11), `m1_gate_bypasses` (124/124), `policy_rev4_section10` (40/40), `adversarial_gate` (25/25), `adversarial_ordinary` (16/16), `adversarial_regression` (57/57), `adversarial_m1_18` (41/41), and `policy::v4` unit tests (263/263, including `dir_scan::tests::names_options_and_folds`) all pass. (Note: in [m1_57_follow_ups.rs](file:///home/rodrigo/atrium-wt/M1-57-policy-follow-ups/crates/atrium-core/tests/m1_57_follow_ups.rs#L517-L540), `d210_a_grep_pattern_is_not_a_path` tests `grep` in `home`/`home+any`/`full-access` and `rg` with `NotHard` in `home`, and would benefit from adding combined-flag/multi-pattern rows and the post-positional `-e` regression rows from Finding 1.)
