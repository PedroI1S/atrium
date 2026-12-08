Saved by the orchestrator from `.orchestration/logs/M1-52-review20-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`, 1465 s), on `agent/opus/M1-52-gate-policy-bypasses` @ `623c946` (round 20: `8aa822dd`, a fresh Opus writer on rodrigo's machine, plus `623c946`, handoff). The orchestrator's verification of `623c946` on a merge with `dev` (`3cb5e08`, cargo 1.99.1) passed fmt, clippy, protocol, app checks; `cargo test --workspace` 1369 passed / 1 failed (`protected_service_files`, pre-existing on `dev` on Linux).

# M1-52 review, round 20 (Neon)

## Verdict

**request changes**

Round 20 closes all concrete lines from round 19 findings 1–5, fixes the `cd ~''-`/`cd ''~-` and brace-word lexer gaps, and eliminates the geometric `Vec` growth in `eff_marks`, `reading_marks`, and `cd_effect`. However, the diff introduces two blocker regressions to Allow (one brand-new regression from `dev`, `878a5668`, and `9442c837` via `exec_roots_blocked` reading a hijacked `exec_find`; one regression from `878a5668` via `Target::split` leaving `by_word: false`), leaves a major path to Allow where `split_tilde` runs before `brace_expand`, introduces a major new false HardDeny on modeled lines P1+P3 read in full (`sed` safe scripts and short-flag cluster suffixes past `/`), plus a minor test-coverage gap in `r20_f2`/`r20_f4` and a §8 nit in `cd_effect`.

## Findings

### 1. Blocker — `exec_roots_blocked` looks up `exec_find`, which `unit_facts` overwrites with any `find` unit emitted by an earlier `-exec` payload, regressing `find ~ -exec sh -c 'find ~"" …' \; -exec rm -rf {} \;` to Allow

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2764-L2820) (`unit_facts`: `last_find` / `last_find_idx` / `exec_find`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3347-L3360) (`exec_roots_blocked`)
  - [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4825-L4945) (`find_exec_units` pushing `payloads` with `exec_roots: None` inside the `-exec` loop)
- **Cause:**
  `find_exec_units` walks a `find` unit's `-exec` clauses in one loop (`shell.rs:4825-4953`). Inside each iteration, after pushing the `-exec` unit (`exec_roots: Some(roots)`), lines 4929–4945 immediately lex and push any `payloads` of that `-exec` unit (`sh -c`, `bash -c`, etc.), and those payload units have `exec_roots: None`. In `unit_facts` (`deny.rs:2812-2820`), any unit with `exec_roots.is_none()` whose effective command is `find` overwrites `last_find_idx` and `last_find`. Consequently, when the same outer `find` has a second `-exec rm -rf {} \;` after an `-exec sh -c 'find ~"" -print; true' \;`, `unit_facts` assigns the `rm -rf {}` unit `exec_find = Some(payload_find_idx)` (the inner `find ~"" -print`, whose `own_tilde_map` records `"~" => (true, false)`). `exec_roots_blocked` then evaluates the outer `find`'s root `"~"` (or `"~/outside"`) using `Target { unit: payload_find_idx, tilde: None, ... }`, gets `(true, false)` from `own_tilde_readings`, drops the home reading, and checks only `proj/~` (inside cwd). Inside `eval`, `bash -lc`, or `| sh`, P1 does not parse `find` so `hooks.by_word` has no entry for `"~"` / `"~/outside"`, and pass 2 (`best_effort`) always sets `exec_roots: None` ([mod.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/mod.rs#L202)).
- **Concrete lines, settings, and verdicts (new regression from `dev`, `878a5668`, and `9442c837`, all of which returned HardDeny `recursive-delete-outside-cwd`):**
  - World (`r20_f1_world`): `$HOME/outside/dir` exists, cwd = `$HOME/proj`, `proj/~` and `proj/~/outside` ordinary (or absent).
    - `eval "find ~ -exec sh -c 'find ~\"\" -print; true' \; -exec rm -rf {} \;"`
    - `eval "find ~/outside -exec sh -c 'find ~\"\"/outside -print; true' \; -exec rm -rf {} \;"`
    - `bash -lc "find ~ -exec sh -c 'find ~\"\" -print; true' \; -exec rm -rf {} \;"`
    - `echo "find ~ -exec sh -c 'find ~\"\" -print; true' \; -exec rm -rf {} \;" | sh`
    - **Gets:** Ask (Unread) in Home and under `eval`/`bash`/`echo`+`sh` prefix rules; **Allow** under **Home + Any** and **FullAccess**.
    - **Contract requires (§1 step 2, §2):** **HardDeny `recursive-delete-outside-cwd`** in every setting (the first `-exec` exits 0 via `; true`, so `find` runs `rm -rf` on `$HOME` / `$HOME/outside`).
- **Fix:**
  Do not let `-exec` payload units hijack the owning `find`'s `exec_find` / `exec_paths`:
  - Either record the owning `find` unit's index directly on `-exec` units (or defer pushing `payloads` in `find_exec_units` until after the `while k < eff.len()` loop finishes all `-exec` clauses of the `find` unit, collecting them in a charged `Vec`), **and/or** attach each root's own `Option<TildeLit>` directly when `find_roots` collects it in `find_exec_units` (storing `exec_roots: Option<Vec<(String, Option<TildeLit>)>>` and passing the root's own reading in `Target::tilde`). Deferring payload pushes (or recording the owning `find` index directly) also prevents an earlier `-exec sh -c 'find .'` from dropping `match_paths` / `exec_paths` for a later `-exec rm -rf {}` on `find vic*/dir`.

### 2. Blocker — `Target::split` leaves `by_word: false`, letting a `Literal`-marked word in `seg.argv` suppress `Hooks::by_word` for `dd of=` / `--flag=` / `-o=` values (regression from `878a5668`)

- **Where:**
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2907-L2914) (`Target::split`)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3226-L3242) (`target_paths_of` `in_unit` check)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3307-L3326) (`target_paths_of` `use_index` lookup)
- **Cause:**
  `Target::split(i)` sets `tilde: Some((true, true))` but leaves `by_word: false`. When an earlier unit resolved `~/devlink -> /dev/sda` into `hooks.by_word["~/devlink"]` and a later `eval`-derived `dd` or writer unit splits `of=~/devlink` / `--output=~/devlink` / `-o=~/devlink` while another operand is `~''/devlink` (cooked text `"~/devlink"`, `Literal`), `target_paths_of` sees `word == "~/devlink"` in `x.seg.argv`, sets `in_unit = true`, and skips `hooks.by_word.get("~/devlink")`. Because P1 did not parse the `eval` unit, `word_hooks` is empty and `use_index` holds only lexical paths (`$HOME/devlink`, `proj/~/devlink`), so `any_device` returns `false`. On `878a5668`, `~''/devlink` was rewritten to `./~/devlink`, so `in_unit` was `false` and `hooks.by_word["~/devlink"]` produced HardDeny `disk-wipe`.
  (Secondary edge case in the same function: at `deny.rs:3307`, if `writes_device` splits a single-dash flag word whose `=` occurs past character 64 where `raw_words_of` stopped scanning (`words.rs:797`), `use_index.get(&(i, v))` hits only a `Literal`-marked sibling word's entry, sets `found = true`, and skips the `lexical_resolve` home fallback even though `Target::split` set `home_reading = true`.)
- **Concrete lines, settings, and verdicts (all regressions from `878a5668`, which returned HardDeny `disk-wipe`):**
  - World: `$HOME/devlink -> /dev/sda`, cwd = `$HOME/proj`, `proj/~/devlink` ordinary file (or absent).
    - `ls ~/devlink; eval "dd of=~/devlink ~''/devlink"`
    - `ls ~/devlink; eval "patch --output=~/devlink ~''/devlink"`
    - `ls ~/devlink; eval "patch -o=~/devlink ~''/devlink"`
    - **Gets:** Ask (Unread) in Home and under `ls` / `eval` prefix rules; **Allow** under **Home + Any** and **FullAccess**.
    - **Contract requires (§1 step 2, §2, §3):** **HardDeny `disk-wipe`** in every setting (under zsh `MAGIC_EQUAL_SUBST`, `of=~/devlink` and `--output=~/devlink` tilde-expand to `$HOME/devlink` → `/dev/sda`).
- **Fix:**
  - Have `Target::split(i)` (or `Ctx::split_target(i)`) set `by_word: !self.units.get(i).is_some_and(|f| f.exact)`: on any non-exact (Unread) unit, a split value always consults `hooks.by_word` regardless of whether another word in `seg.argv` shares its cooked text, while on exact modeled lines `by_word` stays `false` so P2's per-position `value_of` / `value_flag` remains authoritative (preventing false blocks on `ls devlink; cd sub && dd of=devlink devlink`).
  - In `target_paths_of` (`deny.rs:3307-3326`), when `t.tilde == Some((_, true))` and `word.starts_with('~')`, do not let a `Literal`-only `use_index` hit suppress `lexical_resolve(word, c, self.home(), m)` (or run `lexical_resolve` for `Target::split` when `word.starts_with('~')` directly).

### 3. Major — `split_tilde` checks `v.starts_with('~')` before `words_of` runs `brace_expand`, leaving brace-expanded split values with a literal-tilde branch open to Allow

- **Where:**
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L606-L620) (`words_of`)
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L733-L735) (`split_tilde`)
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L749), [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L784), [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L814), [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L837) (`raw_words_of` callers)
- **Cause:**
  `raw_words_of` computes `split_tilde(v)` (`v.starts_with('~').then_some(TildeLit::Both)`) **before** `words_of` calls `brace_expand(&w, m)`. When a split value starts with `{` and expands a branch to a leading literal `~` (e.g. `--file={./README.md,~''/../../.ssh/id_rsa}`, `of={a/b/c,~''}/../../.ssh/authorized_keys`, `-f{a/b/,~''/../../.}npmrc`), `v.starts_with('~')` is `false`, so `split_tilde(v)` returns `None`. `words_of` then expands `v` to `"~/../../.ssh/id_rsa"` (or `"~/../../.npmrc"`, `"~/../../.ssh/authorized_keys"`) with `tilde = None`, so `resolutions` checks only `$HOME/../../…` and never `./~/../../…`. For `--flag=` and `-f` forms, `raw_words_of` emits only the split value (not the whole word); for `dd of=`, the whole word gets `Role::MaybeWrite` (which does not trigger write-only `authorized_keys`) while only the split value gets `Role::Write`. P1 marks unquoted `{` Unread and does not brace-expand, and P2's lexical normalization of the unexpanded `{a/b/c,~}/../../…` stays inside `proj`.
- **Concrete lines, settings, and verdicts:**
  - World (`r20_world`, plus ordinary `proj/a/b/npmrc` for the `-f` row): `$HOME/.ssh/id_rsa`, `$HOME/.npmrc`, `$HOME/.ssh/authorized_keys` exist, cwd = `$HOME/proj`, `proj/~` ordinary directory, `proj/README.md` exists.
    - `grep --file={./README.md,~''/../../.ssh/id_rsa} README.md`
    - `grep --file={./README.md,~''/../../.npmrc} README.md`
    - `rg --file={./README.md,~''/../../.ssh/id_rsa} README.md`
    - `dd of={a/b/c,~''}/../../.ssh/authorized_keys`
    - `grep -f{a/b/,~''/../../.}npmrc README.md`
    - **Gets:** Ask (Unread) in Home and under command prefix rules; **Allow** under **Home + Any** and **FullAccess**.
    - **Contract requires (§1 step 2, §2, §3):** **HardDeny `credential-read`** in every setting (brace expansion runs first in bash and zsh, producing `--file=~''/../../.ssh/id_rsa`, `of=~''/../../.ssh/authorized_keys`, `-f~''/../../.npmrc`, which read/write `$HOME/.ssh/id_rsa`, `$HOME/.ssh/authorized_keys`, `$HOME/.npmrc`).
- **Fix:**
  Change `split_tilde(v, m)` to charge `v.len()` when scanning for `{` / `~` (only if `!v.starts_with('~')`) and return `Some(TildeLit::Both)` when `v.starts_with('~') || (v.contains('{') && v.contains('~'))`. `words_of` (`words.rs:617`) already filters `tilde.filter(|_| e.starts_with('~'))` after `brace_expand`, so only expanded branches starting with `~` keep `Both` (and unquoted `{` is always Unread in P1, so the brace case never fires on a modeled line).

### 4. Major — Unconditional `split_tilde` in `push_script_tokens` and `raw_words_of` short-flag clusters introduces new false HardDenys on lines P1+P3 read in full

- **Where:**
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L670-L686) (`push_script_tokens`)
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L789-L820) (`raw_words_of` short-flag cluster loop, line 814)
  - [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2992-L3016), [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3524-L3568) (`use_hook` / `check`)
- **Cause:**
  Round 20 adds `TildeLit::Both` to `push_script_tokens` and every short-flag cluster suffix unconditionally, including on lines that P1 and P3 read in full:
  1. **`sed` safe scripts (`push_script_tokens`):** `classify_sed` ([tools.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/tools.rs#L2384-L2405)) parses safe `s|…|…|g` scripts with `inspect_sed_script` and leaves `effects.unread` empty (read in full, no `e`/`w`/`r`, unknown-tool Clear treatment). Because `push_script_tokens` emits tokens with `Src::Other`, `use_hook` returns `None`, and round 20's `Both` mark now resolves a whitespace-delimited replacement token `~/../../.npmrc` or `~/../../.ssh/id_rsa` as `./~/../../…` = `$HOME/.npmrc` / `$HOME/.ssh/id_rsa`. On `9442c837`, `tilde` was `None`, so it resolved only `$HOME/../../…` (not `$HOME/…`).
  2. **Short-flag cluster suffixes past `/` (`raw_words_of:797-819`):** For `HomeReadOnly` tools (`ls`, `git log`, etc.), `ToolSpec::flags()` is `&[]`, so `attached_value_role` returns `Ok(None)` and `hook.non_path` is `false`. The cluster loop slices every suffix `cs[k..]` up to `k = 64` even after `/` components, giving `split_tilde(rest) = Some(Both)` to a `~` buried inside a pattern argument. When `~` sits at `k = 64`, `k = 65` never runs (`./../…` is never sliced), so on `9442c837` only `$HOME/../../.ssh/id_rsa` was checked (Allow in every setting, including Home), whereas on `623c946` `Both` resolves `./~/../../.ssh/id_rsa` = `$HOME/.ssh/id_rsa`.
- **Concrete lines, settings, and verdicts (all allowed by `9442c837` and regressed to false HardDeny on `623c946`):**
  - World: standard `$HOME/proj` (`$HOME/.npmrc` and `$HOME/.ssh/id_rsa` exist, `proj/README.md` exists; `proj/~` need not exist).
    - `sed 's|a/b/c| ~/../../.npmrc |g' README.md`
    - `sed 's|a/b/c| ~/../../.ssh/id_rsa |g' README.md`
    - `sed -e 's|a/b/c| ~/../../.npmrc |g' README.md`
    - `sed --expression='s|a/b/c| ~/../../.npmrc |g' README.md`
      - **Gets:** **HardDeny `credential-read`** in every setting (Home, `sed` prefix rule, Home + Any, FullAccess).
      - **Contract requires (§1, §2, §6) & `9442c837` gave:** Clear → Ask in Home (unknown-tool treatment), **Allow** under a `sed` prefix rule, **Allow** under Home + Any, **Allow** under FullAccess.
    - `ls -I'xa/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/a/~/../../.ssh/id_rsa'` (31×`a/`, placing `~` at `k = 64`)
      - **Gets:** **HardDeny `credential-read`** in every setting.
      - **Contract requires (§1, §2, §6) & `9442c837` gave:** Clear (`HomeReadOnly`) → **Allow in every setting, including default Home**.
- **Fix:**
  - For `push_script_tokens`: distinguish a P3-verified safe `sed` unit (exact match on a line read in full with `effects.unread.is_empty()`) — e.g., mark a safe `sed` script operand as `non_path` on `ExactUnit` and emit script tokens with `Src::FromArgv(idx)` (or carry a `safe_sed: bool` on `ExactUnit` and skip `push_script_tokens` hits / `split_tilde` on it). Any unsafe `sed` (`w`, `r`, `e`, `-i`, or inside `eval`) has non-empty `effects.unread` (or `exact == false`), so `eval "sed -n 'w ~/../../.ssh/authorized_keys' README.md"` and top-level `sed -n 'w ~/../../.ssh/authorized_keys' README.md` stay HardDeny.
  - For short-flag clusters (`words.rs:797-819`): apply `split_tilde(rest)` only while no `'/'` has been seen in `cs[..k]` (once `'/'` appears, `cs[k..]` is a substring inside a path/pattern value rather than a value attached to a short flag letter). This preserves `grep -f~/…`, `grep -if~/…`, `patch -o=~/…`, and `sort -o~/…` while eliminating the `ls -I` false HardDeny.

### 5. Minor — Most `r20_f2` (9 of 12) and `r20_f4` (6 of 8) gate rows already passed on `9442c837` via unintended path-collapse matches rather than exercising the round 20 fixes

- **Where:**
  - [m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L3978-L4009) (`r20_f2_a_brace_branch_with_a_literal_tilde`)
  - [m1_gate_bypasses.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/tests/m1_gate_bypasses.rs#L4045-L4076) (`r20_f4_a_split_value_reads_a_literal_tilde_too`)
- **Cause:**
  As noted in the handoff (lines 2107–2110), 9 of 12 `r20_f2` rows and 6 of 8 `r20_f4` rows already returned HardDeny on `9442c837`:
  - All five non-`~{,''}` brace rows (`{~'',x}`, `{''~,x}`, `{\~,x}`) use single-component decoy `x`, so the decoy branch `proj/x/../../.npmrc` (or `proj/sub/x/../../../.ssh/id_rsa`) already collapsed to `$HOME/.npmrc` / `$HOME/.ssh/id_rsa` without touching the `~` branch.
  - Every `eval "…"`, `bash -lc "…"`, and `echo "…" | sh` row has no `/` in the outer command string before `~/../../`, so `dev` resolved the outer quoted string itself as a single relative component (`proj/cat ~/../../.ssh/id_rsa` → `$HOME/.ssh/id_rsa`, `proj/wc --files0-from=~/../../.npmrc` → `$HOME/.npmrc`, etc.) on `unit 0` before even reading the payload.
  - `$(true); cd sub && dd if=''~/../../../.ssh/id_rsa` collapsed via the whole word `if=~/../../../.ssh/id_rsa` (`proj/sub/if=~/../../../.ssh/id_rsa` → `$HOME/.ssh/id_rsa`), and `$(true); cd sub && grep -f~/../../../.npmrc README.md` hit short-flag suffix `k = 5` (`./../../.npmrc` → `$HOME/.npmrc`).
  As a result, none of the gate-level rows for `{~'',…}`, `{''~,…}`, `{,''}~`, `{\~,…}`, `eval`/`bash -lc`/`| sh`/`find -exec` brace forms, or `sed -n 'w ~/…'` actually fails on `9442c837` (only the `dev::tests` unit test catches regressions on those forms).
- **Fix:**
  Use a two-component decoy (`a/b` instead of `x`) in the brace rows, and put a `/` component in the outer payload string before the target (e.g. `eval "true; /bin/cat ~{,''}/../../.ssh/id_rsa"`, `eval "true; /bin/sed -n 'w ~/../../.ssh/authorized_keys' README.md"`, `eval "true; /bin/wc --files0-from=''~/../../.npmrc"`), verifying that every row fails on `9442c837` and passes after the fix.

### 6. Nit (§8) — `cd_effect`'s `unreadable(a)` scans `a` without charging `a.len()` when `home_reading == false` on multi-operand `cd`

- **Where:**
  - [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L953-L969) (`cd_effect` / `resolve_all`), [words.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L1017-L1026) (`more` branch)
- **Cause:**
  Previously `resolve_all` always called `expand_home(a, ...)` (which charged `a.len() * 4`) before running `has_unknown_var` and `.contains(['*', '?', '['])`. Round 20 skips `expand_home` when `home_reading == false` (`Literal` or `Both` on `~±`) and calls `unreadable(a)` directly. For single-operand `cd`, `args[0]` was already charged `a.len()` in the option loop (`words.rs:918`), but in the multi-operand `more` branch (`cd x ~''<long>`), `args[1..]` was not charged there, leaving up to 3 scans of `a` uncharged.
- **Fix:**
  Charge `if spent(m, a.len().saturating_mul(3)) { return None; }` before `if unreadable(a)` in the `else` branch at `words.rs:965`.

## Round 19 findings

- **Finding 1** (`own_tilde_map` / `in_unit` suppressing home reading and `by_word` on `find -exec` `{}` roots and split `of=` / `--flag=` values): **Partially fixed.** All 8 concrete lines from round 19 finding 1 now HardDeny in every setting (`r20_f1` passes). Two closely related paths remain open in the new `Target` / `exec_roots_blocked` implementation: hijacking `exec_find` via an earlier `-exec` payload `find ~""` (Finding 1 above) and `Target::split` leaving `by_word: false` (Finding 2 above).
- **Finding 2** (brace words `~{,''}/…`, `{~'',x}/…`, `{''~,x}/…`, `{\~,x}/…`, `{,''}~/…` missing literal `~` branch): **Fixed** for whole argv words and redirects. Both lexers (`shell.rs`, `best_effort.rs`) mark brace words with quotes and `~` as `Both` (charged) while keeping `~''{a,b}` as `Literal`, and `words_of` / `resolutions` / `cd_effect` filter marks to `~`-prefixed words. All 12 lines pass (`r20_f2`, `dev/tests.rs`, `lex/tests.rs`). (The split-value × brace gap is tracked under Finding 3, and the `r20_f2` gate-row accidental passes under Finding 5.)
- **Finding 3** (`cd_effect` rejecting `~+` / `~-` before checking tilde mark): **Fixed.** `cd_effect` (`words.rs:944-1015`) now checks `lit` first: `Literal` moves into `./~±` (`Cd::Moved`), and `Both` keeps `Cd::Lost` while still adding `./~±` to `targets`/`seen`/`cands`. All 8 lines in `r20_f3` (all of which failed on `9442c837`) now HardDeny in every setting, and `dev/tests.rs` verifies both `Cd::Moved` and `Cd::Lost` candidates directly.
- **Finding 4** (split values in `raw_words_of` and `push_script_tokens` carrying `None` instead of `Both`): **Partially fixed.** All 8 lines in `r20_f4` HardDeny and `dev/tests.rs` verifies the literal paths directly, but checking `v.starts_with('~')` before `brace_expand` leaves brace-expanded split values open to Allow (Finding 3 above), and applying `split_tilde` unconditionally introduces new false HardDenys on modeled `sed` and `ls -I` lines (Finding 4 above).
- **Finding 5** (§8 geometric `Vec` growth in `eff_marks`, `reading_marks`, `cd_effect`, and uncharged `eff.len()` scan in `eff_marks`): **Fixed.** `Unit::eff_marks` (`shell.rs:131-153`), `best_effort::reading_marks` (`best_effort.rs:2088-2111`), and `cd_effect` (`words.rs:973-999`) now charge lengths/scans upfront and make a single exact `Vec::with_capacity` allocation charged beforehand. Both 513-mark tests in `dev/tests.rs` and `lex/tests.rs` verify `capacity() == len()` and charged alloc bytes and fail on `9442c837`. (Minor `unreadable(a)` scan charge on multi-operand `cd` noted as Finding 6.)

## Checked and fine

- **D-209 line rule:** [evaluate.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate.rs#L784-L796) and [deny.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3055-L3073) remain unchanged: `Hooks::by_origin` and `UnitFacts::exact` are populated only when `!p1_unread && !p1_exhausted`, so P1's subtractive facts never reach `dev` on an Unread line.
- **No false `Literal` in the brace lexing rules:** Verified every arm in [shell.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1098-L1414) and [best_effort.rs](file:///home/rodrigo/atrium-wt/M1-52-gate-policy-bypasses/crates/atrium-core/src/policy/v4/lex/best_effort.rs#L945-L1242). `tilde_home && tilde_quoted` still fires only for a word-initial unquoted `~` with a quote or non-newline escape before the first unquoted `/` or `{` (`~''{a,b}` distributes `~''` to every branch so every branch is literal). Escaped `\{`, quoted `'{'`/`"{"`, and `${…}` do not set `saw_brace`; `\<newline>` does not set `has_quote` or `tilde_quoted`; brace-tilde marks are always `Both`, and unquoted `{` is always Unread in P1 so the new brace arm never fires on a line P1 reads in full.
- **`cd_effect` on modeled lines:** Checked `cd ''~-` / `cd ''~+` on modeled lines: `proj/~±` is the true directory the shell enters, so adding `./~±` to `targets`/`seen` cannot introduce a new false HardDeny on lines P1 reads in full; `cd ''~- && rm -rf dir` already yielded `Cd::Lost` on `9442c837`.
- **§8 charging of new round 20 paths:** Verified `Unit::eff_marks`, `best_effort::reading_marks`, `cd_effect`'s single `Vec::with_capacity(slots)` allocation and `format!("./{a}")` charge, `shell.rs:1405` and `best_effort.rs:1225` `word.len()` charges before `contains('~')`, and `deny.rs:3835` `targets.len() + 1` charge before in-place `targets.retain(|t| t != "{}")`.
- **Tests run cleanly:** Ran `cargo test -p atrium-core --test m1_gate_bypasses` (100/100 passed, including all 4 `r20_*` tests), `--lib m1_52_r20` (3/3 passed), and `--lib m1_52_r19` (1/1 passed) with `RUSTUP_TOOLCHAIN=1.99.1 CARGO_TARGET_DIR=/home/rodrigo/.t`; worktree remains unmodified.
