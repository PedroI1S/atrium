Saved by the orchestrator from `.orchestration/logs/M1-52-review19-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `9442c837` (round 19: `a0e5acd4`, a new Opus writer, plus `9442c837`, clippy). The orchestrator's verification of `9442c837` on a merge with `dev` (`cb1ade2e`) passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1358 passed / 0 failed; policy suites 23.3 s / 6.3 s / 1.6 s (run while Neon was reviewing). Round 20 rework is the next shift's first step.

# M1-52 review, round 19 (Neon)

## Verdict

**request changes**

The architectural move from mutating cooked words to carrying `TildeMarks` cleanly closes round 18 findings 1, 3, and 5 and preserves the D-209 line rule, but the round 19 diff introduces three blocker regressions from `878a5668` to Allow (and one major gap from the handoff's "Not by construction" list that is a real path to Allow), plus one minor §8 under-charge.

## Findings

### 1. Blocker — `own_tilde_map` and `target_paths_in`'s `in_unit` check let a `Literal`-marked word in `seg.argv` suppress the home reading (and `Hooks::by_word`) of `find -exec`'s `{}` roots and of split `of=` / `--flag=` values

- **Where:**
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2637-L2673) (`own_tilde_map`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3009-L3045) (`tilde_readings`, `own_tilde_readings`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3164-L3190) (`target_paths_in`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3276-L3305) (`delete_blocked`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3646-L3649) (`dd` `of=`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3733-L3746) (`rm_recursive` splicing `exec_roots`)
  - [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3850-L3852) (`writes_device` `--flag=` / `-o=`)
- **Cause:**
  `own_tilde_map` maps word text to `(literal, home)` using only `x.seg.argv` and `x.seg.redirects`, and `tilde_readings` / `target_paths_in` query it by text for strings that did **not** come from `x.seg.argv`:
  1. **`find -exec` `{}` roots.** The handoff's "Not by construction" assumes the exec unit has no word with the same text as `find`'s root. When it does — e.g. `find ~ -exec rm -rf ~'' {} \;` — the exec unit's `seg.argv` is `["rm", "-rf", "~", "{}"]` with `tilde = [(Argv(2), Literal)]` and `exec_roots = Some(["~"])`. `own_tilde_map` records `"~" => (true, false)`. `check` splices `exec_roots` into `targets` as bare strings `["~", "~"]`; `delete_blocked` deduplicates them by text and queries `tilde_readings(1, "~")` → `(true, false)` (literal only, dropping `$HOME`), while `target_paths_in` sees `"~"` in `x.seg.argv`, sets `in_unit = true`, and also skips `hooks.by_word.get("~")`. `delete_blocked` checks only `proj/~` (inside cwd) and returns `false`. Because `find` is a `ConditionalRunner` (`reads_recursively == false`), P2 emits no hard deny; pass 2 (`best_effort`) has `exec_roots: None` and skips `Literal` under `fixed_cwd`.
  2. **Split `of=` / `--flag=` / `-o=` values.** On a `dd` or writer unit that also carries a `Literal`-marked word with the same cooked text as the RHS after `=` (e.g. `dd of=~/../../dev/sda ~''/../../dev/sda` inside `eval`, `bash -lc`, `| sh`, or `find -exec`, where P2 has no unit), `own_tilde_map` stores `"of=~/../../dev/sda" => (false, true)` and `"~/../../dev/sda" => (true, false)`. `check` / `writes_device` strips the key and calls `is_device(i, "~/../../dev/sda")`, which queries `own_tilde_readings` for `"~/../../dev/sda"` and receives `(true, false)` from `argv[2]`, suppressing the home reading that normalized to `/dev/sda`.
- **Concrete lines, settings, and verdicts (all regressions from `878a5668`, which hard-denied all of them):**
  - World: `$HOME/outside/dir` exists, cwd = `$HOME/proj`, `proj/~` and `proj/~/outside` ordinary (or absent); for the link variant, `$HOME/proj/link -> $HOME/outside` and `proj/~/proj/link` ordinary.
    - `find ~ -exec rm -rf ~'' {} \;` (and `+`, or `{} ~''`)
    - `find ~/outside -exec rm -rf ~''/outside {} \;`
    - `find ~/proj/link -exec rm -rf ~''/proj/link {} \;`
    - **Gets:** Ask (Unread) in Home and under a `find` prefix rule; **Allow** under **Home + Any** and **FullAccess**.
    - **Contract requires (§1 step 2, §2):** **HardDeny `recursive-delete-outside-cwd`** in every setting.
  - World: `$HOME` of depth $D$ (e.g. `/Users/u` or `/tmp/h`, $D = 2$; use $D$ `..` components so `$HOME/<D × ..>/dev/sda` is `/dev/sda` while `proj/~/<D × ..>/dev/sda` is not).
    - `eval "dd of=~/../../dev/sda ~''/../../dev/sda"`
    - `eval "patch --output=~/../../dev/sda ~''/../../dev/sda"`
    - `eval "patch -o=~/../../dev/sda ~''/../../dev/sda"`
    - **Gets:** Ask (Unread) in Home and under an `eval` prefix rule; **Allow** under **Home + Any** and **FullAccess**.
    - **Contract requires (§1 step 2, §2, §3 D-176):** **HardDeny `disk-wipe`** in every setting.
- **Fix:**
  - Keep `{}`-originated `find` roots distinct from the exec unit's own targets in `check` / `delete_blocked` (e.g. carry `(word, from_exec_root)` or resolve `{}` roots against `exec_find` — the `find` unit's own `tilde_readings` and `word_hooks` — and allow `hooks.by_word` lookup whenever a target came from `exec_roots`, regardless of whether `seg.argv` also contains that string).
  - For values split from `of=` (`deny.rs:3648`) and `--flag=` / `-o=` (`deny.rs:3851`), do not look up `tilde_readings` / `own_tilde_map` on `v`; pass an explicit tilde override (for a split value starting with `~`, read `(true, true)` — home plus `./v` — never `(true, false)` from another word in `seg.argv`).

### 2. Blocker — Ending `tilde_open` on `{` drops the literal mark (`None` instead of `Both`) on `~{,''}/…`, regressing the literal-tilde branch from `878a5668` to Allow; brace words starting with `{` that expand to a literal `~` (`{~'',x}/…`, `{''~,x}/…`, `{,''}~/…`) also miss `./~…`

- **Where:**
  - [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1334-L1337), [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1380-L1388)
  - [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1183-L1188), [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1212-L1221)
  - [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L606-L662)
- **Cause:**
  In bash and zsh, brace expansion runs before tilde expansion, so `~{,''}/../../.ssh/id_rsa` expands to **both** `~/../../.ssh/id_rsa` (home-expanded) **and** `~''/../../.ssh/id_rsa` (quoted tilde prefix → literal `./~/../../.ssh/id_rsa` = `$HOME/.ssh/id_rsa`). Because an unquoted `{` clears `tilde_open`, `~{,''}/…` now receives `lit = None` (home only) instead of `TildeLit::Both`. Likewise, words starting with `{` that contain quoting and expand a branch to a literal leading `~` (`{~'',x}/…`, `{''~,x}/…`, `{\~,x}/…`, `{,''}~/…`) have `tilde_home == false` and `!word.starts_with('~')`, so they also get `lit = None`; after `brace_expand` turns them into `~/…`, `resolutions` checks only `$HOME/…` and never `./~/…`.
- **Concrete lines, settings, and verdicts:**
  - World (`r19_f4` world): `$HOME/.ssh/id_rsa` and `$HOME/.npmrc` exist, cwd = `$HOME/proj`, `proj/~` and `proj/sub/~` are ordinary directories.
    - `cat ~{,''}/../../{.npmrc,x}` (regression from `878a5668`, which hard-denied it)
    - `$(true); cd sub && cat ~{,''}/../../../.ssh/id_rsa` (regression from `878a5668`)
    - `$(true); cd sub && cat ~{,''}/../../../.npmrc` (regression from `878a5668`)
    - `eval "cat ~{,''}/../../.ssh/id_rsa"`, `bash -lc "cat ~{,''}/../../.ssh/id_rsa"`, `echo "cat ~{,''}/../../.ssh/id_rsa" | sh`, `find . -exec cat ~{,''}/../../.ssh/id_rsa \;` (all regressions from `878a5668`)
    - `cat {~'',x}/../../{.npmrc,x}`, `$(true); cd sub && cat {~'',x}/../../../.ssh/id_rsa`, `eval "cat {''~,x}/../../.ssh/id_rsa"`, `eval "cat {,''}~/../../.ssh/id_rsa"`
    - **Gets:** Ask (Unread) in Home and under command prefix rules; **Allow** under **Home + Any** and **FullAccess** (`raw_hit` does not match because `~{,}/../../` breaks the `~/.ssh/` and `~/.npmrc` anchors; P2 does not brace-expand `{.npmrc,x}`, does not follow `cd sub` when `p1_unread`, and does not parse `eval`/`bash -lc`/`| sh`/`find -exec`).
    - **Contract requires (§1 step 2, §2):** **HardDeny `credential-read`** in every setting.
- **Fix:**
  - In `dev/shell.rs` and `lex/best_effort.rs`, track whether any quote or non-newline escape occurred in the word (`has_quote`) and whether an unquoted `{` was seen (`saw_brace` / `tilde_brace`). Keep `tilde_home && tilde_quoted => Some(TildeLit::Literal)`; otherwise, if `(!tilde_home && word.starts_with('~')) || (saw_brace && has_quote && word.contains('~'))`, mark `Some(TildeLit::Both)`. (An unquoted `{` is always Unread in P1, so this can never fire on a line P1 reads in full, and `Both` only adds readings.)
  - In [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L615) (`words_of`), propagate `tilde.filter(|_| e.starts_with('~'))` so non-`~` branches of a brace expansion (e.g. `{~'',/etc/passwd}`) never get `./` prepended; guard `resolutions` and `cd_effect` on `word.starts_with('~')` as well.

### 3. Blocker — `cd_effect` rejects `~+` / `~-` before checking the word's tilde mark, regressing `cd ~''-` / `cd ~''+` from `878a5668` to Allow (and missing `cd ''~-` / `cd ''~+`)

- **Where:** [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L913-L948) (`cd_effect` / `resolve_all`, specifically line 921)
- **Cause:**
  `resolve_all` runs `if a.starts_with("~+") || a.starts_with("~-") || stack_form(a) { return None; }` before inspecting `lit`. On `878a5668`, `~''-` and `~''+` were rewritten to `./~-` and `./~+`, so they bypassed this check and `cd_effect` followed them into `proj/~-` / `proj/~+`. In round 19, `a` remains `"~-"` / `"~+"` with `lit = Some(TildeLit::Literal)` (or `Both` for `''~-` / `''~+`), so `resolve_all` returns `None`, `cd_effect` returns `Cd::Lost(vec![])`, and `proj/~-` / `proj/~+` never enters `seen` or `cands`. A later relative read of `../../.ssh/id_rsa` or `../../.npmrc` is checked only at `$HOME` and `proj`, neither of which lands on `$HOME/.ssh/id_rsa` or `$HOME/.npmrc`.
- **Concrete lines, settings, and verdicts:**
  - World: `$HOME/.ssh/id_rsa` and `$HOME/.npmrc` exist, cwd = `$HOME/proj`, `proj/~-` and `proj/~+` are ordinary directories.
    - `eval "cd ~''- && cat ../../.ssh/id_rsa"` (regression from `878a5668`)
    - `eval "cd ~''+ && cat ../../.npmrc"` (regression from `878a5668`)
    - `$(true); cd ~''- && cat ../../.ssh/id_rsa` (regression from `878a5668`)
    - `$(true); cd ~''+ && cat ../../.npmrc` (regression from `878a5668`)
    - `eval "cd ''~- && cat ../../.ssh/id_rsa"`, `$(true); cd ''~- && cat ../../.npmrc`
    - **Gets:** Ask (Unread) in Home and under `cd`/`cat`/`eval` prefix rules; **Allow** under **Home + Any** and **FullAccess** (on `878a5668`, the `~''-` / `~''+` lines were **HardDeny `credential-read`** in every setting).
    - **Contract requires (§1 step 2, §2):** **HardDeny `credential-read`** in every setting.
- **Fix:**
  In `cd_effect` (`words.rs:913-948`):
  - If `lit == Some(TildeLit::Literal)`, do not treat `~+` / `~-` as stack/`$PWD`/`$OLDPWD` forms and do not call `expand_home`; check `has_unknown_var(a) || a.contains(['*', '?', '['])` and resolve `./{a}` in each `c` of `cands` (`Cd::Moved`).
  - If `lit == Some(TildeLit::Both)` and `(a.starts_with("~+") || a.starts_with("~-"))`, set `readable = false` (so the `cd` still yields `Cd::Lost` for the `$OLDPWD`/`$PWD` reading) **and** still resolve `./{a}` into `targets` so `proj/~-` / `proj/~+` is added to `seen` and `cands`.

### 4. Major — Split values in `raw_words_of` (`key=value`, `--flag=value`, short-flag cluster suffixes, `sed`/`awk` tokens, assignments) carry `None` instead of `Both`, leaving a real path to Allow on literal `~` paths

- **Where:** [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L675), [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L731), [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L766), [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L792), [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L814)
- **Cause:**
  The handoff's "Not by construction" lists values split from `key=value`, `--flag=value`, flag cluster suffixes, `sed`/`awk` tokens, and assignments as carrying no mark because none starts with a word-initial `~`. Precisely because the `~` is **not** word-initial, POSIX/bash/dash always treat it literally in `dd if=~/…`, `wc --files0-from=~/…`, `grep -f~/…`, and `sed 'w ~/…'`, and zsh treats it literally in `grep -f~/…`, `sed 'w ~/…'`, `dd if=''~/…`, and `wc --files0-from=''~/…`. Passing `None` causes `resolutions` to resolve them only as `$HOME/…` and never `./~/…`.
- **Concrete lines, settings, and verdicts:**
  - World (`r19_f4` world): `$HOME/.ssh/id_rsa`, `$HOME/.npmrc`, `$HOME/.ssh/authorized_keys` exist, cwd = `$HOME/proj`, `proj/~` and `proj/sub/~` are ordinary directories.
    - `$(true); cd sub && dd if=''~/../../../.ssh/id_rsa`
    - `$(true); cd sub && wc --files0-from=''~/../../../.npmrc`
    - `$(true); cd sub && grep -f~/../../../.npmrc README.md`
    - `$(true); cd sub && dd of=''~/../../../.ssh/authorized_keys`
    - `eval "dd if=''~/../../.ssh/id_rsa"` (and `eval "dd if=~/../../.ssh/id_rsa"` in bash/dash)
    - `eval "wc --files0-from=''~/../../.npmrc"`
    - `eval "sed -n 'w ~/../../.ssh/authorized_keys' README.md"`
    - **Gets:** Ask (Unread) in Home and under command prefix rules; **Allow** under **Home + Any** and **FullAccess** (P2 either does not follow `cd sub` or does not parse `eval`; `dev` resolves only `$HOME/…`; `raw_hit` does not match `~/../../` or `authorized_keys`).
    - **Contract requires (§1 step 2, §2):** **HardDeny `credential-read`** in every setting.
- **Fix:**
  In `raw_words_of` (`words.rs:731, 766, 792, 814`) and `push_script_tokens` (`words.rs:675`), pass `v.starts_with('~').then_some(TildeLit::Both)` instead of `None`. `Both` only adds the true literal `./~…` reading alongside the existing home reading, so it introduces no false HardDeny on lines P1 reads in full (and non-path flag values like `grep -e~/…` are still skipped by `hook.non_path`).

### 5. Minor (§8) — `eff_marks`, `reading_marks`, and `cd_effect` under-charge geometric `Vec` growth (and `eff_marks` scans `eff` before charging its length)

- **Where:**
  - [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L115-L143) (`Unit::eff_marks`)
  - [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L2055-L2081) (`reading_marks`)
  - [words.rs](crates/atrium-core/src/policy/v4/evaluate/dev/words.rs#L940-L946) (`cd_effect`)
- **Cause:**
  1. Both `eff_marks` and `reading_marks` charge `tilde.len() * size_of::<(usize, TildeLit)>()` and then return `tilde.iter().filter_map(...).collect()`. Because `FilterMap`'s `size_hint().0` is `0`, `Vec::collect` starts at capacity `0` and grows geometrically (`4, 8, 16, …, next_power_of_two(m)`), allocating up to ~2× peak / ~4× cumulative bytes and performing up to ~2× uncharged element copies (unlike `extract_find_exec_cmds` at `best_effort.rs:2958-2959`, which counts `n` and calls `reserve_exact(n)`).
  2. `eff_marks` calls `strings_bytes(eff)` (iterating all of `eff`) before charging `eff.len()` (unlike `reading_marks` at `best_effort.rs:2067`).
  3. In `cd_effect` (`words.rs:941-945`), `out.extend(...)` after `spent_alloc(m, a.len() + 2 + size_of_val(cands))` uses amortized doubling when `out` is non-empty (`TildeLit::Both`, e.g. `out.len() == 1` with `cands.len() == 66` reserves capacity 128 instead of 67), unlike `resolutions` at `words.rs:656` which uses `reserve_exact(cands.len())`.
- **Concrete line, setting, and verdict:**
  - `find . -exec echo ~'' ~'' … \;` (e.g. 513 marked args) under any setting with a tight `ComputeBudget`: `eff_marks` and `reading_marks` charge `513 * 16 = 8,208` alloc bytes while `Vec::collect` allocates 1,024 slots (`16,384` peak / `~32 KiB` cumulative) and copies `~1,020` elements uncharged. Contract §8 requires every allocation and copy to be charged by its size before it happens (failing closed with `Exhausted` / Ask if the budget cannot pay).
- **Fix:**
  - Charge `eff.len()` before `strings_bytes(eff)` in `eff_marks`.
  - In `eff_marks` and `reading_marks`, count matching entries `n` (or allocate `Vec::with_capacity(tilde.len())` once after charging `tilde.len() * size_of`), and push into it so there is one exact allocation and zero reallocations.
  - Call `out.reserve_exact(cands.len())` before `out.extend(...)` in `cd_effect`.

## Round 18 findings

- **Finding 1** (`~''/x` rewrite breaking `by_eff`, `by_word`, `eff_hook`): **Fixed.** Cooked words stay `~…` in both lexers; `r19_f1` cases match P2's facts again. (Note: keeping `~…` exposed the text-collision regression in round 19 finding 1.)
- **Finding 2** (`{` not ending tilde prefix): **Partially fixed.** The home-expansion bypasses (`r19_f2`) are fixed, but setting `tilde_open = false` without marking `~{,''}` as `Both` regressed the literal-tilde branch to Allow (round 19 finding 2).
- **Finding 3** (`~''` rewrite corrupting re-parsed payloads): **Fixed.** Payloads read the un-rewritten cooked `~…` and never inherit outer marks (`r19_f3`).
- **Finding 4** (`''~/…`, `""~/…`, `\~/…` read as home only): **Fixed for whole argv words and redirects** (`r19_f4`, `TildeLit::Both`, `find -exec`), with the remaining gaps in split values (`key=value`, `--flag=value`, cluster suffixes, script tokens), brace forms (`~{,''}`, `{~'',x}`), and `cd ''~-` / `cd ~''-` reported in round 19 findings 2–4.
- **Finding 5** (`insert_str(0, "./")` uncharged growth): **Fixed.** `insert_str` is removed and `cur.tilde` pushes use `grow` / `vec_push_budgeted`. (New §8 under-charges in `eff_marks`, `reading_marks`, and `cd_effect` are reported in round 19 finding 5.)

## Checked and fine

- **D-209 line rule:** [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L784-L796) and [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3009-L3027) still restrict `Hooks::by_origin` and `exact` to lines P1 read in full (`!p1_unread && !p1_exhausted`). On any P1-Unread line, `tilde_readings` never removes `home` via P1 hooks.
- **No false `Literal` where the shell expands `~` to home:** Checked every match arm in [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1091-L1388) and [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L948-L1221). `tilde_home && tilde_quoted` fires only for a word-initial unquoted `~` with a quote or non-newline escape before the first unquoted `/` or `{`. `\<newline>` neither starts a quote nor sets `tilde_quoted`; substitutions (`$(…)`, `${…}`, `` `…` ``, `<(…)`) do not set `tilde_quoted`; trailing `\` at EOF does not set `tilde_quoted`.
- **No new false HardDeny on lines P1 reads in full:** `TildeLit::Literal` cannot fire on a line P1 reads in full (P1 emits `UnsupportedTildeForm` for any byte other than `/` or word-boundary after word-initial unquoted `~`). `TildeLit::Both` only adds the true literal `./~…` reading (on `'~'`, `"~"`, `\~`, `''~`, `""~`), and on `''~`/`""~` the exact unit's `tilde_literal` hook still wins in `check` and `tilde_readings`.
- **Marks never reach code payloads:** `subs`, `payloads`, `bodies`, here-strings, `deferred_payloads`, `extract_code_payloads`, and `find -exec` `payloads` all lex cooked text fresh with no outer marks.
- **Other `expand_home` users listed in the handoff:**
  - `env -C`: [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4587-L4664) wraps the `-C` directory and command words with `quote(...)` (single quotes) before re-lexing `cd '<dir>' && …`, so leading `~` words automatically receive `TildeLit::Both` and check both home and `./~…`.
  - `search_glob_hit` and `glob_escape`: operate on `ToolSubject::Paths` (non-shell inputs), where shell quote-removal marks do not apply.
- **`MarkCursor` and `own_tilde_map` / `convert` / `RawUnits::covers` charging:** `MarkCursor` handles interleaved ascending `Argv` and `Redirect` indices in linear time; `own_tilde_map` charges scan, string copies, and map capacity upfront; `convert`, `unit_bytes`, `estimate_unit_bytes`, and `RawUnits::covers` account for `tilde`.
