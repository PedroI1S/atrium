Saved by the orchestrator from `.orchestration/logs/M1-52-review7-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `ecc39c9d`. Before the review, the orchestrator's verification on a merge with `dev` passed except one test outside policy (`atrium-agents` `gate_withdraw` saturation, a timing race that passes 5 of 5 alone): 1298 passed; policy suites as fast as `dev`. After this review the driver decided D-205 (a closed list of units that make the cwd unknown): findings 1–3 and 5 are rework under it, finding 4 is settled by it.

> **Security escalation (Blocker):** Three distinct classes in `may_change_cwd` / `command_at` / `after_paren` still flip the working directory to `CwdState::Unknown` after commands that **cannot** move the shell's cwd within the model (or are outside-the-model parts under D-204), dropping `dev`'s exact HardDeny hits (`credential-read`, `recursive-delete-outside-cwd`, `disk-wipe`) to **Allow** under `FullAccess` and unscoped `Any` rules, and **Ask (Unread)** in `Home`. Examples on the `r6_world` fixture: `echo $(date) .; cat key_link`, `echo $(cd sub); cat key_link`, `arr=(.); cat key_link`, `command -v cd; cat key_link`, `print foo*; cat key_link`, `printf [ok]; cat key_link`, `set foo*; cat key_link`, `set +J; cat key_link`, `shopt -- cdable_vars; cat key_link`, `shopt -z; cat key_link`, `let 2*3; cat key_link`, `read -p '[y/n] ' ans; cat key_link`, `declare -f; cat key_link`, `alias; cat key_link`, `trap; cat key_link`, `setopt pipefail; cat key_link`, `export "$VAR"; cat key_link`, `set "$X"; cat key_link`.

# M1-52 review, round 7 (Neon)

## Verdict

**request changes** — 5 findings (3 blockers, 2 minors).

---

## Findings

### 1. Blocker — `Word::after_paren` and `is_assignment` across dropped parentheses turn substitutions, arithmetic, and array literals into `UnknownCwd` (HardDeny → Allow)

- **Location:** [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L2196-L2249), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1683-L1689), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1857-L1861)
- **Cause:**
  1. `lex_exact_core` sets `cur.after_paren = true` on **every** dropped `(`, `)`, `()`, `((`, `))`, and `may_change_cwd` feeds every marked word to `command_at`. That marks words that are **not** current-shell command positions: an ordinary argument right after `)` of `$(…)` or `<(…)`, the first word inside a subshell `$(cd sub)`, and the first identifier inside arithmetic `$((cd + 1))`.
  2. Because `(` is a word boundary ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L72-L77)), a compound array assignment `arr=(.)` or `arr=(cd)` lexes as `["arr=", "."]` / `["arr=", "cd"]`. Even without `after_paren`, `command_at` skips `arr=` via `is_assignment` and classifies `.` / `cd` as `CommandAt::MayMove`.
  - In all of these cases `p1_unread` is true, so `may_follow` is false, `cwd_state` becomes `CwdState::Unknown`, Unit 1's relative operands are not resolved by P2 and Unit 1 is omitted from `unit_cwds`, and `dev`'s best-effort pass sees no protected lexical path and no P2 canonical hook.
- **Concrete lines and verdicts** (fixture `r6_world`: `proj/key_link -> ~/.ssh/id_rsa`, `proj/sub/link -> ~/.ssh/id_rsa`, `proj/victim -> home/outside/dir`, `proj/devlink -> /dev/sda`):
  - `echo $(date) .; cat key_link` (and with `; rm -rf victim/dir`, `; dd of=devlink`, `; wc --files0-from=sub/./link`)
  - `diff <(echo a) .; cat key_link` (and all four tails)
  - `echo $(cd sub); cat key_link` (and all four tails — `$(cd sub)` runs in a subshell and cannot move the parent shell's cwd)
  - `echo $((cd + 1)); cat key_link` (and all four tails — arithmetic variable `cd`)
  - `arr=(.); cat key_link` (and all four tails), `arr=(cd); cat key_link` (and `; dd of=devlink`, `; wc --files0-from=sub/./link`)
  - **Actual verdict:** **Allow** under `FullAccess` and `Home` + unscoped `Any` rule; **Ask (Unread)** in `Home`.
  - **Contract verdict (§1 step 2, §5, D-204):** **HardDeny** (`credential-read` / `recursive-delete-outside-cwd` / `disk-wipe`) in every setting, as on `dev`. Under D-204, dropped parentheses, command substitutions, arithmetic, and compound assignments are outside §3 and assumed not to change the shell's cwd, and none of these commands can move the parent shell's cwd in `sh`, `bash`, or `zsh`.
- **Fix:**
  - Preferred (strictly faithful to D-204, which explicitly places "a dropped parenthesis" and "a compound assignment" outside the model): stop calling `command_at` on `after_paren` words to produce `MayMove` (only set `sets_state`), and in `command_at` stop skipping `is_assignment` when the next word followed a dropped parenthesis (so `arr=(cd)` doesn't read `cd` as a command word). Move `f() { cd sub; }; f; cat x` in `r3_f4` (and the marked-paren unit rows in `p2_tests.rs`) to D-204 alongside `f() $(printf 'c%s' d) sub; f; cat x`, which is already there.
  - Alternative (only if `f() { cd sub; }` / `case a in a) cd sub` must stay `MayMove`): never mark `after_paren` after `(`, `((`, `))`, or a `)` that closed an earlier `(` (including `$(…)` and `<(…)`), only mark after `()` right after a single function-name word or an unmatched `)` in a `case` arm, and still stop `is_assignment` before a dropped `(`.

### 2. Blocker — `MayMove` is still too broad on `command -v`/`-V`, non-matching operand globs, `shopt --`/`-z`, `set +J`/`+G`/`+o autocd`/`-o noautocd`, ordinary array/builtin args, and read-only `MAY_MOVE_CWD` invocations (HardDeny → Allow)

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1492-L1510), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1883-L2263)
- **Cause:** Several paths in `command_at` and its helpers return `CommandAt::MayMove` for commands that **cannot** move the cwd or make a later non-`cd` word move it in `sh`, `bash`, or `zsh`, flipping `cwd_state` to `Unknown` and dropping relative hard-deny hits that `dev` caught:
  1. **`command -v` / `command -V` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1883-L1904)):** skips `-v`/`-V` and classifies the queried name (`cd`, `eval`, `alias`, `.`, …) as `MayMove`, though `command -v`/`-V` never executes its operand in any shell.
  2. **Unfiltered operand globs ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1951), [L2033](crates/atrium-core/src/policy/v4/paths/command.rs#L2033-L2035), [L2102](crates/atrium-core/src/policy/v4/paths/command.rs#L2102-L2104), [L2150](crates/atrium-core/src/policy/v4/paths/command.rs#L2150-L2152), [L2255](crates/atrium-core/src/policy/v4/paths/command.rs#L2255-L2258)):** `print_may_move`, `set_may_move`, `shopt_may_move`, `enable_may_move`, and `assigned_name_may_move` return `MayMove` on *any* unquoted glob character (`*`, `?`, `[`), even when the word cannot expand to an option (`-…`/`+…`) or special hash/option name — e.g. `print foo*`, `printf [ok]`, `set foo*`, `shopt -u foo*`, `enable foo*`, `export foo*`, and arithmetic `let 2*3` (where `*` is multiplication and `let` only assigns integers).
  3. **`shopt --` and invalid `shopt` flags ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2106-L2113)):** `shopt_may_move` does not recognise `--` (so `--` hits `_ => MayMove`) and maps any letter outside `s u p q o` to `MayMove`, though bash `shopt` has no other option letters (invalid flags error without changing state) and `sh`/`zsh` have no `shopt`.
  4. **Option polarity in `set_may_move` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2221-L2251)):** treats `+J`, `+G`, `+o autocd`, `-o noautocd`, `+o nullglob`, `-o nonullglob` as `MayMove`, though all of them turn `AUTO_CD`/`NULL_GLOB` **off** in zsh (and error in `sh`/`bash`).
  5. **Ordinary arrays, option arguments, and display-only `-f` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1946-L2002), [L2169-L2178](crates/atrium-core/src/policy/v4/paths/command.rs#L2169-L2178)):**
     - `is_element_assignment` and `assigned_name_may_move` treat *any* `[` as `MayMove` instead of only elements of `SPECIAL_HASHES`, catching ordinary array assignments (`a[0]=1`, `export 'a[0]=1'`) and prompt/option values (`read -p '[y/n] ' ans`).
     - `assigns_may_move` treats any `-f` on `declare`/`typeset`/`local` as `MayMove`, though bare `declare -f` / `typeset -f` (without zsh's autoload `-u`/`-U`/`-k`/`-z`) only **prints** function definitions. ([p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12305) likewise tests `typeset -f ls` instead of `typeset -fu ls`.)
  6. **Unconditional `MayMove` for read-only/non-moving forms in `MAY_MOVE_CWD` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1492-L1510), [L1906-L1911](crates/atrium-core/src/policy/v4/paths/command.rs#L1906-L1911)):** `alias` (with no `=`), `trap` (no args, `-p`, `-l`), `setopt`/`unsetopt` (no args or non-moving options like `pipefail`, `errexit`, `nomatch`, `unsetopt autocd`, `setopt noautocd`), `functions` (no `-u`/`-U`/`-c`/`-M`), `autoload` (no args), `zmodload` (no args or `-e`), and `emulate` (no args, or `sh`/`zsh`/`ksh` without `-c`) cannot move the cwd in `zsh` and are `command not found` in `sh`/`bash`.
- **Concrete lines and verdicts** (fixture `r6_world`, settings `Home`, `Home` + unscoped `Any`, `FullAccess`):
  - `command -v cd; cat key_link` (also `command -V cd; cat key_link`, `command -pv cd; cat key_link`, `command -v cd; dd of=devlink`, `command -v cd; wc --files0-from=sub/./link`, `command -v eval; rm -rf victim/dir`)
  - Each of the following before `; cat key_link`, `; rm -rf victim/dir`, `; dd of=devlink`, and `; wc --files0-from=sub/./link`:
    - `print foo*`, `print -r foo*`, `printf foo*`, `printf [ok]`
    - `set foo*`, `set -e foo*`, `set +J`, `set +G`, `set +o autocd`, `set -o noautocd`
    - `shopt -- cdable_vars`, `shopt -u foo*`, `shopt -z`
    - `enable foo*`, `enable -n foo*`
    - `let 2*3`, `read -p '[y/n] ' ans`, `a[0]=1`, `export 'a[0]=1'`, `declare -f`, `declare -f foo`, `export foo*`
    - `alias`, `alias -p`, `alias ll`, `trap`, `trap -p`, `trap -l`, `setopt`, `setopt pipefail`, `unsetopt nomatch`, `unsetopt autocd`, `functions`, `autoload`, `zmodload`, `emulate`, `emulate sh`
  - **Actual verdict:** **Allow** under `FullAccess` and `Home` + unscoped `Any`; **Ask (Unread)** in `Home`.
  - **Contract verdict (§1 step 2, §5, D-201):** **HardDeny** (`credential-read` / `recursive-delete-outside-cwd` / `disk-wipe`) in every setting, as on `dev`.
- **Fix:**
  - In `command_at`'s `command` loop: if an option before `--` contains `v` or `V`, stop unwrapping and return `CommandAt::Plain` (query-only, sets nothing).
  - For operand globs in `print_may_move`, `set_may_move`, `shopt_may_move`, `enable_may_move`, `assigned_name_may_move`: only return `MayMove` when the glob can actually match the moving token (e.g., for option words, only if the first byte is `-`/`+` or an unquoted glob `*`/`?`/`[` that can match `-`/`+`, and for `print`/`printf` specifically `-…v…`; for `shopt` names only when `-s` is set or a prior word could expand to `-s`, and the glob can match `autocd`/`nullglob`; for `ASSIGNS`/`-v` names only if it can match one of `SPECIAL_HASHES` or `<special_hash>[…]`).
  - In `shopt_may_move`: handle `--` (`options_done = true`) and do not return `MayMove` on unknown/invalid option letters.
  - In `set_may_move`: only turn-on forms (`-J`, `-G`, `-o` without leading `no` matching `autocd`/`nullglob`, `+o` with leading `no` matching `autocd`/`nullglob`) return `MayMove`; turning them off only sets `sets_state`.
  - In `is_element_assignment` and `assigned_name_may_move`: require the array/hash name before `[` (or the whole name) to be in `SPECIAL_HASHES` (not arbitrary `a[0]=1` or `read -p '[y/n] '`); remove `let`/`integer`/`float` from `MayMove` (`sets_state` only); in `assigns_may_move`, require both `f` and an autoload/copy/define flag (`u`/`U`/`k`/`z`) rather than bare `-f`.
  - Give `alias`, `trap`, `setopt`, `unsetopt`, `functions`, `autoload`, `zmodload`, and `emulate` small argument readers (parallel to `set_may_move`/`shopt_may_move`) so read-only / non-moving forms stay `Plain` (setting `sets_state` where state changes) while moving forms (`alias f='cd sub'`, `trap 'cd sub' DEBUG`, `setopt autocd`, `unsetopt noautocd`, `setopt -m …`, `functions -u ls`, `autoload -Uz cd`, `zmodload zsh/parameter`, `emulate zsh -c …`, `emulate csh`) remain `MayMove`.

### 3. Blocker — Remaining D-204 violations in `set_may_move`, `shopt_may_move`, and `assigned_name_may_move` drop HardDeny hits to Allow

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1952-L1953), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2102-L2104), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2214-L2258); test rows at [p2_tests.rs](crates/atrium-core/src/policy/v4/paths/p2_tests.rs#L12025-L12026)
- **Cause:** Round 6 updated `command_at`, `assigns_may_move`'s option branch, and `print_may_move` to stop returning `MayMove` on outside-the-model live expansions (`$`, `` ` ``) and braces (`{`) per D-204, but left three checks returning `MayMove` on them:
  - `set_may_move`: `let dynamic = has_live_expansion(a) || has_unquoted_brace(a) || a.has_unquoted_glob();` returns `MayMove` at lines 2219, 2234, and 2257.
  - `shopt_may_move`: `if has_live_expansion(a) || has_unquoted_brace(a) || a.has_unquoted_glob()` returns `MayMove` at line 2103.
  - `assigned_name_may_move`: `matches!(c, b'$' | b'`') && matches!(p, Unquoted | DoubleQuoted)` returns `true` (`MayMove`) at lines 1952–1953 (affecting `ASSIGNS`, `print -v`, and `printf -v`).
- **Concrete lines and verdicts** (fixture `r6_world`, settings `Home`, `Home` + unscoped `Any`, `FullAccess`):
  - `set "$X"; cat key_link`, `set -o "$OPT"; cat key_link`, `set {a,b}; cat key_link`
  - `shopt -u "$OPT"; cat key_link`, `shopt -u {autocd,nullglob}; cat key_link`
  - `export "$VAR"; cat key_link`, `read "$VAR"; cat key_link`, `printf -v "$VAR" 1; cat key_link`, `print -v "$VAR" 1; cat key_link`
  - (and each with `; rm -rf victim/dir`, `; dd of=devlink`, `; wc --files0-from=sub/./link`)
  - **Actual verdict:** **Allow** under `FullAccess` and `Home` + unscoped `Any`; **Ask (Unread)** in `Home`.
  - **Contract verdict (§1 step 2, D-204):** **HardDeny** (`credential-read` / `recursive-delete-outside-cwd` / `disk-wipe`) in every setting, as on `dev`. Parameter/command substitutions and brace expansions are outside §3, so under D-204 they must not make the cwd unknown and drop a later hard-deny hit.
- **Fix:** Remove `has_live_expansion` and `has_unquoted_brace` from the `MayMove` triggers in `set_may_move`, `shopt_may_move`, and `assigned_name_may_move` (set `*sets_state = true` instead, keeping the cwd known). Move `p2_tests.rs` lines 12025–12026 (`set $X`, `set -o $X`) to the D-204 known-and-hit loop, and add integration tests for these lines on `r6_world`.

### 4. Minor — `print_may_move` misses a later `-v` after an earlier `-v` or a value-taking option of `print` (false HardDeny within the model)

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2026-L2074)
- **Cause:**
  1. On a `-v NAME` whose `NAME` is plain, line 2069 immediately `return`s `Ok(CommandAt::Plain { .. })`, stopping before any later `-v` option. Both `bash` and `zsh` parse `printf` / `print` options in a loop where the last `-v` wins.
  2. For zsh `print`, options `-f`, `-u`, and `-C` take a separate argument word (`print -f '%s' -v …`, `print -u 1 -v …`, `print -C 1 -v …`). When that argument does not start with `-`, line 2042 `break`s out of the option loop before reaching `-v`.
- **Concrete lines and verdicts** (fixture `b3_world` + ordinary `proj/sub/x`, where `proj/x -> ~/.ssh/id_rsa`; every word is within §3 and §4, zero outside-model constructs):
  - `printf -v X -v 'options[autocd]' on; sub; cat x`
  - `printf -v X -v 'functions[ls]' 'cd sub'; ls; cat x`
  - `print -v X -v 'options[autocd]' on; sub; cat x`
  - `print -f '%s' -v 'options[autocd]' on; sub; cat x`
  - `print -u 1 -v 'options[autocd]' on; sub; cat x`
  - **Actual verdict:** **HardDeny** (`credential-read`) in `Home`, `Home` + unscoped `Any`, and `FullAccess` (resolves `cat x` at `proj/x`, whereas zsh enters `proj/sub` and reads ordinary `proj/sub/x`).
  - **Contract verdict (§1 "over-approximation never produces a hard-deny hit", §2, §5, D-201):** **Ask (Unread)** in `Home`; **Allow\*** under `Home` + unscoped `Any` and `FullAccess` (matching `r5_print_v_and_a_globbed_printf_option_make_the_cwd_unknown`).
- **Fix:** In `print_may_move`, when `-v`'s name is not moving, advance `k` past the option (and its separate name word if `v + 1 == b.len()`) and `continue` the loop instead of returning early; for `is_print`, when an option cluster ends with a value-taking flag (`f`, `u`, `C`) with no attached argument, skip its argument word (`k += 2`, charging it if needed, stopping at `after_paren`) instead of breaking.

### 5. Minor (§8) — Two budget under-charges in round 6's new code

- **Location:** [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1324-L1347), [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2031-L2061)
- **Cause:**
  1. `cd_subtree_writers` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L1326-L1330)) allocates three `Vec`s of length `units.len()` (`memo`, `visiting`, and the collected `Vec<Option<UnitIndex>>`), but `charge_alloc` only charges `memo` and `visiting` (`size_of::<Option<Option<UnitIndex>>>() + 1`), omitting `size_of::<Option<UnitIndex>>()` per unit (up to 8 KiB at `MAX_UNITS`).
  2. `print_may_move` ([command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2031)) charges `3 * a.len() + 1` (glob, expansion, scan for `'v'`), then for an attached name (`print -v<name>` / `printf -v<name>`, [L2060-L2061](crates/atrium-core/src/policy/v4/paths/command.rs#L2060-L2061)) calls `assigned_name_may_move` — two further full passes over `&b[v + 1..]` — without charging them (unlike the separate-word branch at L2063).
- **Concrete lines and settings:** Any command with a harmless `set` and many units (e.g. `set -e` plus 500 units under a tight allocation budget), or `printf -v<128 KiB name> x` under a tight compute budget: work/allocation runs beyond what was charged before it (§8: "Every stage charges it before doing the work … Allocations are charged by size before they are made").
- **Fix:** Add `std::mem::size_of::<Option<UnitIndex>>()` to `cd_subtree_writers`'s per-unit `charge_alloc` (and cover the `harmless_set.iter().any` scan); charge `assigned_name_may_move`'s passes on the attached `-v<name>` slice before calling it (or charge `5 * a.len() + 1` at L2031).

---

## Round 6 findings

1. **Finding 1 (blocker: `MayMove` too broad):** **Not closed.** The `sets_state` / `MayMove` split landed and the seven round-6 concrete lines (`print hello`, `export X=1`, `unset X`, `hash -r`, `printf -v X 1`, `set -f`, `set foo -J`) now give HardDeny in every setting (`r6_f1_state_setters_with_no_cd_keep_the_cwd_and_its_hard_denies`), but `MayMove` still fires on the remaining non-moving commands, non-matching globs, `command -v`/`-V`, dropped-paren non-command positions, and `$`/`{` arguments listed in Findings 1–3 above.
2. **Finding 2 (blocker: `~` after empty quotes or quoted `=`):** **Fixed.** `PrevRaw` in [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L866-L878) and `Word::eq_tilde` in [model.rs](crates/atrium-core/src/policy/model.rs#L65-L72) track raw adjacency; [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1301-L1305) gates the home reading on `eq_tilde` and unquoted `=`/`~`; both `m1_52_r6_tilde_after_empty_quotes_or_a_quoted_eq_is_literal` and `r6_f2_tilde_after_empty_quotes_or_a_quoted_eq_is_literal_in_values` verify the exact contract verdicts.
3. **Finding 3 (major: `set` stays a possible writer outside the `cd` check):** **Fixed.** `subtree_writers` and `pipeline_writers` treat `set` as an unknown tool (possible writer) again; `cd_subtree_writers` and `earlier_cd_writer` restrict the harmless-`set` exemption exclusively to `may_follow`; `r6_f3_set_stays_a_possible_writer_outside_the_cd_check` verifies `AfterPossibleWriter`, `PipelineWithPossibleWriter`, and Deny/Allow rule precedence.
4. **Finding 4 (minor: §8 charges):** **Fixed.** All four round-6 items (`next_cwd_after_cd`'s two scans at [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2565), `dir_enterable`'s copy at [command.rs](crates/atrium-core/src/policy/v4/paths/command.rs#L2629-L2630), `resolve_kv_hard_deny_aliases`'s clone + `push_vec_charged` at [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1344-L1347), and `value_hooks` stopping when spent at [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2547-L2551)) are properly charged before their work.

---

## Checked and fine

- **Owned paths:** All 13 modified files in `54a47d1d..HEAD` stay strictly within the brief's owned paths (`crates/atrium-core/src/policy/` excluding `ledger.rs`, `crates/atrium-core/tests/m1_gate_bypasses.rs`, and `docs/agents/handoffs/M1-52-gate-policy-bypasses.md`). No public types changed.
- **Moved test rows (`r3_f4`, `r4_f3`, `p2_tests.rs`):** Every row moved to HardDeny in `r3_f4` (`cd${IFS}sub`, `$X sub`, `$(echo cd) sub`, and the three `$(printf …)` paren forms) and `r4_f3` (`command -$X`, `command -$(…)`, `builtin -$X`, `{cd,sub}`, `case … {cd,sub}`, `[c]ommand`, `[b]uiltin`) is outside-the-model under D-204; modeled `cd`, `repeat`, `setopt`, `unsetopt`, `emulate`, `set -o autocd`, `set -J`, `shopt -s nullglob`, and `enable -n cd; cd sub` retain their Unread verdicts. (Only the un-moved `set $X` / `set -o $X` rows in `p2_tests.rs:12025-12026` and `typeset -f ls` at `p2_tests.rs:12305` still need updating per Findings 2 and 3.)
- **Followed-`cd` allowlist (`next_cwd_after_cd`):** Checked against `cd ''` (rejected by `word_entry_path` returning `None`), `cd ~` / `cd ''~`, `-L`/`-P` with no `..`, `/dev/null` and `Dup` redirects, `dir_enterable` on both entry and canonical paths, `earlier_cd_writer`, `state_set_before`, `p1_unread`, and `prev_cd_succeeded`. No case found where a followed `cd` lands in a different directory than the model's cwd.
- **B1, B2, m1, and `dev` hooks (`54a47d1d..HEAD`):** `tilde_literal` propagation through P1/P2/`dev` (`slice_word_budgeted`, `resolve_word_literal`, `word_spelling`, `word_entry_path`, `tilde_readings`, `literal_tilde_paths`), `resolve_kv_hard_deny_aliases` (value resolution at `unit_cwds`, `StoreHit` / path doubts / `UnlistedNameEquivalence` / `multiply_linked_file` / `value_targets` for rules / `value_canonical` for `writes_device`), and `MAX_BYTES` structural caps in `gate.rs` and `evaluate.rs` (including zero-budget tests in [evaluate/tests.rs](crates/atrium-core/src/policy/v4/evaluate/tests.rs#L1031-L1080)) all check out cleanly.
- **Rule disclosure in handoff:** The handoff honestly discloses the one `perl -0pi -e` edit on `command.rs` during round 6; the resulting diff is ordinary source.
