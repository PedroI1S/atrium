Saved by the orchestrator from `.orchestration/logs/M1-52-review17-neon.jsonl` (Gemini 4 Neon `xhigh`, read-only, through `scripts/agent-run agy`), on `agent/opus/M1-52-gate-policy-bypasses` @ `31ebefe7` (round 17: `b4bd170b`, `08bf5e2f`, `31ebefe7`). Before the review, the orchestrator's verification on a merge with `dev` (`23515d10`) passed: fmt, clippy, protocol, app checks, `cargo test --workspace` 1348 passed / 0 failed; policy suites as fast as `dev`. Round 18 follows under D-120, after the driver's design decision.

> **SECURITY ESCALATION:** Four concrete bypasses allow reading `$HOME/.npmrc` / `$HOME/.ssh/id_rsa` (`credential-read`) and wiping `$HOME` / `$HOME/outside` (`recursive-delete-outside-cwd`) to get **`Allow`** under `FullAccess` and `Home + Any` (and **`Ask` (Unread)** under `Home` and prefix rules) instead of **`HardDeny`**:
> 1. **Direct Round 17 regression from `96a9cd58` (`exact_view` Rules (a) and (b)):** `cat </dev/null"${y:+" '~/.npmr?' # "}" ~/.npmr?`, `X="${y:+" cat '~/.npmr?' # "}" cat ~/.npmr?`, `"/usr/bin/${x:+"/env cat '~/.npmr?' # "}/env" cat ~/.npmr?`, and their `rm -rf ~` / `rm -rf ~/outside` counterparts steal P1's `quoted` / `tilde_literal` facts from a decoy inside `"${…}"`.
> 2. **Round 17 nested `-c` origin collision:** `UnitOrigin` records only `(offset, script.len())`, not script identity; a double-quoted `sh -c` script using `\$`, `\<newline>`, and `${x:-""}` makes P1 and `dev` decode different scripts of identical length with a decoy `cat '~/.npmr?' <<:` / `rm -rf ''~ <<:` at the exact same byte offset as `dev`'s live `cat ~/.npmr?` / `rm -rf ~`.
> 3. **Round 17 `eff.contains(p)` origin theft:** `shell.rs` and `best_effort.rs` test `eff.contains(p)` instead of checking only the `-c` script operand, so a `<(echo …)` payload matching `eff[0]` (e.g. `"rm -rf ~; /sh"` / `"cat ~/.npmr?; /sh"`) steals the `-c` script's `UnitOrigin`.
> 4. **Branch-wide M1-52 B1 regression via `exact_view` (`\<newline>` before/after `~`):** `rm -rf \<newline>~`, `rm -rf ~\<newline>/outside`, `cat \<newline>~/.npmr?`, `cat ~\<newline>/.npmrc`, and `cat ~\<newline>/.ssh/id_rsa` are real POSIX line continuations that expand `~` to `$HOME`, but `lex.rs` sets `tilde_literal = true` and `exact_view` hands it to `dev`, turning `dev`'s (`54a47d1d`) `HardDeny` into `Allow` under `FullAccess` / `Home + Any`.

# M1-52 review, round 17 (Neon)

## Verdict

**request changes**

---

## Findings

### 1. Blocker — `deny::exact_view` matches a `dev` unit to a P1 unit without checking per-word source spans (or assignment/wrapper text), letting `"${…}"` decoys steal subtractive facts (direct regression from `96a9cd58`)

- **Location:** [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2666-L2704), [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1008-L1070)
- **Cause:** `UnitOrigin` only records the byte offset of a unit's **first** non-redirect word, and `exact_view` verifies only the final argv strings:
  - **Rule (a)** ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2677-L2689)) checks `skip == x.seg.assignments.len() && e.argv[skip..] == x.seg.argv[..]`. It never checks `e.argv[..skip]` against `x.seg.assignments`, never checks redirects, and never checks that `e.argv[skip + k]` came from the same byte range as `x.seg.argv[k]`.
  - **Rule (b)** ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2691-L2702)) checks only `e.argv[e.pre..] == x.eff && x.seg.argv[k0..] == x.eff`, handing out an `ExactMatch` (all subtractive facts: `quoted`, `tilde_literal`, `non_path`, `expanded`) even when P1 and `dev` disagreed on the wrapper word. (At `96a9cd58`, `wrapped_by_eff` was additive-only.)
  - Because P1's `scan_double_quoted` closes at the inner `"` of `"${y:+"…"}"` while `dev/shell.rs`, `best_effort.rs`, and POSIX shells keep scanning through `scan_dollar_brace`/`skip_dq`, an unquoted `#` inside `"${y:+"…"}"` lets P1 read a quoted/literal decoy inside the expansion and comment out the rest of the line, while `dev`, `best_effort`, and the real shell skip the expansion and execute the live command after it — at the **exact same `UnitOrigin`** and with the **exact same `argv` text**.
- **Concrete command lines and verdicts** (in `proj`, with `$HOME/.npmrc` present and `x`/`y` unset):
  1. Redirect target (hits Rule (a) even with `skip == 0`, no assignments, no wrappers):
     - `cat </dev/null"${y:+" '~/.npmr?' # "}" ~/.npmr?` (real `sh`/`bash`/`dash`/`zsh` runs `cat </dev/null ~/.npmr?` and reads `$HOME/.npmrc`)
     - `rm -rf </dev/null"${y:+" ''~ # "}" ~` (real shell runs `rm -rf </dev/null ~` and deletes `$HOME`)
  2. Leading assignment (hits Rule (a) with `skip == 1`; was `HardDeny` at `96a9cd58`):
     - `X="${y:+" cat '~/.npmr?' # "}" cat ~/.npmr?`
     - `X="${y:+" rm -rf ''~ # "}" rm -rf ~`
  3. Wrapper word (hits Rule (b); was `HardDeny` at `96a9cd58`):
     - `"/usr/bin/${x:+"/env cat '~/.npmr?' # "}/env" cat ~/.npmr?`
     - `"/usr/bin/${x:+"/env rm -rf ''~ # "}/env" rm -rf ~`
  - **Actual verdict:**
    - `FullAccess` and `Home + Any`: **`Allow`** (P2 sees only the decoy `'~/.npmr?'` / `''~`; `dev` matches the P1 unit in `exact_view` and steals `quoted = [true; 8]` or `tilde_literal = true`; `raw_hit` does not match `~/.npmr?` or `~`; `best_effort` produces the same unit and is covered by `RawUnits::covers`).
    - `Home`, `Home + cat` / `Home + rm` prefix rule: **`Ask` (Unread)**.
  - **Contract verdict (§1 step 2, §2, D-204):** **`HardDeny` (`credential-read` / `recursive-delete-outside-cwd`)** in every setting.
- **Fix:**
  1. Remove Rule (b) from `exact_view`. Differently-spelled wrapper words only occur on unmodeled lines and only need P2's additive facts (`canonical`, `matches`, `value_of`, `value_flag`, `cwds`), which `Hooks::by_eff` already provides (preserving `r17_f2` and `r17_f3`).
  2. Record per-word source byte spans `(start, end)` (charged) in P1 (`lex.rs` → `ExactUnit`), `dev/shell.rs`, and `best_effort.rs`, and in `exact_view` require every word of `x.seg.argv` to match both text **and** source span (`e.word_spans[skip + k] == x.word_spans[k]`), and for `skip > 0` require leading assignments to match as well (or require that P1 recorded no lexing `Unread` on the exact unit before storing it in `by_origin`).

---

### 2. Blocker — Nested `sh -c` `UnitOrigin` only stores `(offset, script.len())`, letting two differently decoded scripts of equal length collide

- **Location:** [model.rs](crates/atrium-core/src/policy/model.rs#L455-L493), [units.rs](crates/atrium-core/src/policy/v4/units.rs#L210-L214), [units.rs](crates/atrium-core/src/policy/v4/units.rs#L257-L260), [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1580-L1600), [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1419-L1449), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2666-L2704)
- **Cause:** Inside double quotes, P1's `scan_double_quoted` keeps `\$` as 2 bytes (`\$`), keeps `\<newline>` as 2 bytes (`\` + `\n`, introducing a line break in the inner script), and strips the inner quotes of `${x:-""}` to 6 bytes (`${x:-}`), whereas `dev/shell.rs`, `best_effort.rs`, and real POSIX shells decode `\$` to 1 byte (`$`), remove `\<newline>` (0 bytes), and keep `${x:-""}` as 8 bytes. Because `classify_nested_shell` ([units.rs](crates/atrium-core/src/policy/v4/units.rs#L830-L916)) still recurses into a double-quoted script word that had `UnsupportedQuoteOrEscape`, balancing `\$` + `\<newline>` against `${x:-""}` makes P1 and `dev` decode **different** scripts of the **exact same byte length**, with P1's decoy unit and `dev`'s live unit at the **exact same byte offset** (and P1 swallowing the live line in a `<<:` heredoc that is commented out in `dev` and in the real shell).
- **Concrete command line and verdicts** (in `proj`, with `$HOME/.npmrc` present and `x` unset; literal newlines where shown):
  ```sh
  sh -c "#\$\$\$\$\$\$\$\$\$\$\$\$\$\$\$\$\$\
  cat '~/.npmr?' <<:
  cat ~/.npmr?
  :
  #${x:-""}${x:-""}${x:-""}${x:-""}${x:-""}${x:-""}${x:-""}${x:-""}${x:-""}${x:-""}\$"
  ```
  - **Real `sh`/`bash`/`dash`/`zsh`:** removes `\<newline>`, so line 1 is `#$$$$$$$$$$$$$$$$$cat '~/.npmr?' <<:`, a comment; line 2 executes **`cat ~/.npmr?`** and reads `$HOME/.npmrc`; line 3 runs `:`; line 4 is a comment.
  - **P1:** decodes a 134-byte script whose line 1 ends at `\` `\n` (offset 36), lexes `cat '~/.npmr?' <<:` at **offset 37** (`origin = [(0, line.len()), (37, 134)]`, `quoted = [true; 8]`), and swallows `cat ~/.npmr?` into the `:` heredoc. P2 sees only `cat '~/.npmr?'`.
  - **`dev/shell.rs` and `best_effort.rs`:** decode a 134-byte script whose `#` comment swallows `cat '~/.npmr?' <<:\n` (bytes `0..37`) and lexes live `cat ~/.npmr?` at **offset 37** (`origin = [(0, line.len()), (37, 134)]`). `exact_view` matches it to P1's decoy and steals `quoted = [true; 8]`.
  - (The `rm -rf ~` variant uses 13×`\$`, `rm -rf ''~ <<:`, `rm -rf ~`, and tail `#` + 8×`${x:-""}` + `\$`: both decode 106 bytes with offset 29, deleting `$HOME`.)
  - **Actual verdict:** **`Allow`** under `FullAccess` and `Home + Any`; **`Ask` (Unread)** under `Home` and `Home + sh`/`cat`/`rm` prefix rules.
  - **Contract verdict (§1 step 2, §2, D-204):** **`HardDeny` (`credential-read` / `recursive-delete-outside-cwd`)** in every setting.
- **Fix:** Ensure a nested `-c` unit can carry/match an origin only when P1 and `dev` lexed the **exact same decoded script string**:
  1. In `units.rs` (`process_unit` / `process_text_recursive`), do not propagate `origin_base` (`origin_base = None`) into a `-c` script if the outer shell unit had any P1 lexing `Unread` (`UnsupportedQuoteOrEscape`, `UnquotedByteOutsideModel`, etc.) — on a modeled `-c` line the script word never has one.
  2. In `deny.rs` (`exact_view` / `unit_facts`), also verify by induction that for every nested unit (`origin.len() > 1`), every ancestor shell unit along the origin chain exists in `by_origin` and its decoded script word equals the exact script text `dev` lexed (e.g., by requiring the parent shell unit to have matched `exact_view`, or storing the parent script text check directly so Pass 2 cannot bypass it when `RawUnits::covers` drops the parent).

---

### 3. Blocker — `eff.contains(p)` in `shell.rs` and `best_effort.rs` lets a `<(echo …)` payload matching `eff[0]` steal the `-c` script's `UnitOrigin`

- **Location:** [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1580-L1600), [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1419-L1449)
- **Cause:** To decide whether a payload `p` is the shell unit's `-c` script, both `shell.rs:1590` and `best_effort.rs:1439` check `eff.contains(p)`. That checks **all** words of `eff`, including `eff[0]`. Both `fold_command_word` ([tools.rs](crates/atrium-core/src/policy/v4/tools.rs#L206)) and `shell::base` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2037)) take only the basename after the last `/`, so `eff[0]` can be a path like `"rm -rf ~; /sh"` or `"cat ~/.npmr?; /sh"` (valid relative paths on Unix when the directory holds a `sh` symlink) and still classify as `sh`. When a process substitution `<(\necho 'rm -rf ~; /sh')` emits a payload equal to `eff[0]` with the same length as the `-c` script, `eff.contains(p)` is `true`, and the unmodeled `<(…)` payload's unit gets the exact `UnitOrigin` of P1's modeled `-c` unit.
- **Concrete command lines and verdicts** (in `proj`, with `$HOME/.npmrc` present; literal newline after `<(`):
  ```sh
  "rm -rf ~; /sh" -c "rm -rf ''~;sh" < <(
  echo 'rm -rf ~; /sh')
  ```
  and:
  ```sh
  "cat ~/.npmr?; /sh" -c "cat '~/.npmr?';sh" < <(
  echo 'cat ~/.npmr?; /sh')
  ```
  - **P1:** `\n` after `<(` flushes Unit 0 with `argv = ["rm -rf ~; /sh", "-c", "rm -rf ''~;sh"]` (`len == 3`); `fold_command_word` folds `argv[0]` to `"sh"`; `classify_nested_shell` recurses into the 13-byte script `"rm -rf ''~;sh"` and emits `rm -rf ~` with `tilde_literal = true` at `origin = [(0, line.len()), (0, 13)]` (or `cat '~/.npmr?'` with `quoted = [true; 8]` at `origin = [(0, line.len()), (0, 17)]`).
  - **`dev/shell.rs`:** `code_texts_bounded` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2548-L2568)) extracts `output_texts("\necho 'rm -rf ~; /sh'")` = `"rm -rf ~; /sh"` (13 bytes). At `shell.rs:1590`, `eff.contains("rm -rf ~; /sh")` matches `eff[0]`, setting `base = origin` and giving the unmodeled `rm -rf ~` unit `origin = [(0, line.len()), (0, 13)]` — matching P1's `rm -rf ''~` and stealing `tilde_literal = true` (and `best_effort.rs`'s `collect_shell_proc_sub_payloads` only lexes `echo`, never running `output_texts`).
  - **Actual verdict:** **`Allow`** under `FullAccess` and `Home + Any`; **`Ask` (Unread)** under `Home`.
  - **Contract verdict (§1 step 2, §2, D-204):** **`HardDeny` (`recursive-delete-outside-cwd` / `credential-read`)** in every setting (and directly violates round 17's invariant that an unmodeled unit never carries a modeled P1 unit's origin).
- **Fix:** Stop testing `eff.contains(p)`. In `shell.rs` (`code_texts_bounded`), tag only the `-c` script extracted from `eff`'s primary reading (`shell_c_codes(&eff, m)` when `is_shell(eff[0])`) as eligible for `origin` nesting, leaving all `output_texts`, `<(…)`, `env -S`, and `other_readings` payloads with `None`. Do the same in `best_effort.rs` (tag only the `-c` script from `extract_code_payloads(&eff, budget)` on the primary reading, never `all_alt`, `extra_wrapper_payloads`, or `collect_shell_proc_sub_payloads`).

---

### 4. Blocker — `\<newline>` sets `tilde_literal = true` in `lex.rs`, and `exact_view` hands it to `dev`, bypassing `recursive-delete-outside-cwd` and `credential-read` (regression from `dev` `54a47d1d`)

- **Location:** [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1090-L1093), [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1224-L1270), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L2666-L2689), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3212-L3278), [deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L3375-L3390)
- **Cause:** In POSIX shells (`sh`, `bash`, `dash`, `zsh`), an unquoted `\<newline>` is line continuation removed **before** tokenization, so `\<newline>~` and `~\<newline>/x` expand `~` to `$HOME`. In `lex.rs`, `read_word` handles `\` by setting `started = true` and `contained_quoting = true` ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1250-L1252)) **before** `scan_unquoted_escape` discovers `Some(b'\n')` and consumes `\<newline>` with 0 output bytes:
  - On `rm -rf \<newline>~` or `cat \<newline>~/.npmr?`: `started` is already `true` and `word.is_empty()` is `true`, so `~` sets `tilde_literal = true` ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1268)).
  - On `rm -rf ~\<newline>/outside`, `cat ~\<newline>/.npmrc`, or `cat ~\<newline>/.ssh/id_rsa`: `tilde_prefix_open` is `true`, `\<newline>` sets `contained_quoting = true`, and `/` sets `tilde_literal = true` ([lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1226)).
  - Meanwhile `dev/shell.rs` ([shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L779-L782), [shell.rs](crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L1036-L1045)) and `best_effort.rs` ([best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L764-L767)) also strip `\<newline>`, producing the exact same `argv` at the exact same `UnitOrigin`. `exact_view` matches them and hands `tilde_literal = true` to `dev`, which replaces `$HOME/…` with `./~/…` (inside `proj`), while P2 also skips `~` expansion (`starts_with_unquoted_tilde()` is `false`). For `cat ~\<newline>/.ssh/id_rsa` and `cat ~\<newline>/.npmrc`, `raw_hit` ([deny.rs](crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs#L1966-L1970)) strips `"`, `'`, `\` but not `\n`, so `"cat ~\n/.ssh/id_rsa"` / `"cat ~\n/.npmrc"` misses `raw_hit` too.
  - Note: this originated in M1-52 B1 (`dbc00897`) and refutes the round 17 handoff's "Same text, same reading" invariant through `exact_view`.
- **Concrete command lines and verdicts** (in `proj`, with `$HOME/.ssh/id_rsa`, `$HOME/.npmrc`, `$HOME/outside` present; literal newlines after `\`):
  - `rm -rf \<newline>~` (deletes `$HOME`)
  - `rm -rf \<newline>~/outside` and `rm -rf ~\<newline>/outside` (deletes `$HOME/outside`)
  - `cat \<newline>~/.npmr?`, `cat ~\<newline>/.npmrc`, `cat ~\<newline>/.ssh/id_rsa` (reads `$HOME/.npmrc` / `$HOME/.ssh/id_rsa`)
  - **Actual verdict:** **`Allow`** under `FullAccess` and `Home + Any`; **`Ask` (Unread)** under `Home` and `Home + rm`/`cat` prefix rules. (All were **`HardDeny`** on `dev` at `54a47d1d`.)
  - **Contract verdict (§1 step 2, §2, D-204):** **`HardDeny` (`recursive-delete-outside-cwd` / `credential-read`)** in every setting.
- **Fix:** In [lex.rs](crates/atrium-core/src/policy/v4/lex.rs#L1246-L1255), check `scanner.peek_at(1) == Some(b'\n')` before setting `started = true` and `contained_quoting = true` (consume `\<newline>` and emit `UnreadReason::UnsupportedQuoteOrEscape`, without marking the word as having started or having seen quoting). Then `tilde_literal` stays `false`, the line remains Unread, and both P2 and `dev` resolve `~` to `$HOME` and hard-deny.

---

### 5. Minor — §8 budget charging gaps in round 17's `best_effort.rs` and `evaluate.rs` code

- **Location:** [best_effort.rs](crates/atrium-core/src/policy/v4/lex/best_effort.rs#L1426), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L941-L954), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1326-L1357), [evaluate.rs](crates/atrium-core/src/policy/v4/evaluate.rs#L1393-L1398)
- **Cause:**
  1. `best_effort.rs:1426` computes `eff.iter().map(|w| w.len() + 1).sum::<usize>()` unconditionally for every unit (even when `origin.is_none()`, `shell == false`, or `is_be_shell` just returned `Err(Exhausted)`) without charging `eff.len()` beforehand. On a ~128 KiB line of 1-byte words (`"a ".repeat(65536)`), that is ~65k uncharged iterations after exhaustion.
  2. `evaluate.rs:1326-1345` sums `argv` lengths before charging `argv.len()`, then charges `key + 1` once while calling both `hooks.by_eff.contains_key(argv.as_slice())` and `hooks.by_eff.get_mut(argv.as_slice())` (two full hash+compare passes on a cache hit, three on a miss).
  3. `UnitOrigin` is 60 bytes (`Option<UnitOrigin>` is 64 bytes), so `unit_origins: Vec<Option<UnitOrigin>>` added 64 B/unit at `evaluate.rs:941` without increasing line 950's per-unit allocation charge, `evaluate.rs:1356` charges `size_of::<ExactUnit>() + 48` (128 B < `size_of::<(UnitOrigin, ExactUnit)>()` = 144 B), and `evaluate.rs:1394` charges 48 B for `clashed.insert(origin)` (< `size_of::<UnitOrigin>()` = 60 B).
- **Concrete line & setting:** `"a ".repeat(65_000)` under any setting with a tight budget reaching `best_effort.rs:1426` performs ~65k uncharged steps; contract §8 requires every scan and allocation to be charged before it runs.
- **Fix:**
  - Removing `eff.contains(&p)` for Finding 3 removes `best_effort.rs:1426` entirely.
  - In `evaluate.rs:1326-1345`, charge `argv.len()` before summing `key`, use `if let Some(merge) = hooks.by_eff.get_mut(argv.as_slice())` (single lookup on hits, `entry` on misses), and include `std::mem::size_of::<Option<UnitOrigin>>()` / `std::mem::size_of::<UnitOrigin>()` in the allocation charges at lines 950, 1356, and 1394.

---

## Round 16 findings

1. **Finding 1 (blocker, `UnitHooks::at` per-level count pairing):** **partially fixed** — per-level count matching (`UnitHooks::at`, `Hooks::units`) is removed and all six `r17_f1_*` lines are fixed, but the replacement `UnitOrigin` + `exact_view` mechanism still lets a `dev` unit steal subtractive facts from a different P1 command/decoy (Findings 1–3 above).
2. **Finding 2 (blocker, cwds dropped from fallbacks):** **fixed** — `UnitHooks::merged_paths` and `UnitPaths::merge` are restored in `Hooks::by_eff`, `target_paths_in` with `call_wide == false` restricts redirect target resolution to `exact` units only (`unit_paths(i, true)`), and `r17_f2_*` covers all five `find` rows without regressing `r15_f2`.
3. **Finding 3 (blocker, `spelled_otherwise` missed unquoted `${…}` and backquotes):** **fixed (with regression in the chosen mechanism)** — `spelled_otherwise` and `wrapped_by_eff` are removed and all `r17_f3_*` rows deny, but putting differently-spelled wrappers into `exact_view` Rule (b) instead of leaving them on additive-only `Hooks::by_eff` introduced Finding 1c.
4. **Finding 4 (major, `'2'<in` read as fd in `dev/shell.rs`):** **fixed** — `dev/shell.rs:1324` now requires `quoted_prefix_empty`, matching POSIX, P1, and `best_effort`, and `r17_f4_*` tests all three modeled forms (with the expected Home Ask for `<in` under §6).
5. **Finding 5 (minor, §8 non-UTF-8 redirect decode charge):** **fixed** — `evaluate.rs:1137-1153` charges `3N + 1` compute and `3N` allocation upfront and decodes in a single `utf8_chunks()` pass into `String::with_capacity(3N)` with no second copy.

---

## Checked and fine

- **Modeled lines (no false HardDeny):** On fully modeled §3/§4 lines (simple commands, pipelines, `&&`/`||`/`;`/`\n`, leading/trailing redirects, unquoted fd redirects, quoted digits before redirects, non-ASCII lines via `byte_at` in `dev/shell.rs`, modeled §4 wrappers, and modeled `sh`/`bash`/`dash [-e|-u|-x]... -c SCRIPT` up to `MAX_DEPTH = 6`), P1, `dev/shell.rs`, and `best_effort.rs` compute identical `UnitOrigin`s and match cleanly through Rule (a).
- **Unmodeled sources assigned `origin: None`:** `eval`, `source`, `| sh`, `find -exec`, `$(…)` / backquote / `<(…)` `subs`, here-doc and here-string bodies, `env -S`, `other_readings`, `ambiguous_tail`, `crontab`, and `best_effort` exhaustion recovery all get `origin: None`.
- **`RawUnits::covers` (`dev/mod.rs:265`):** Requires `r.origin == c.origin`, so a raw unit read with exact facts never suppresses a Pass 2 unit that has a different or missing origin.
- **`HookView` and `same_as` indexing (`deny.rs:2626-2653`, `evaluate.rs:1382-1385`):** `same_as` is shifted by `+ pre` for `ExactUnit` and left eff-relative for `by_eff`, matching `HookView::resolved` in both exact and fallback paths.
- **Memoization safety (`shell.rs:622-658`, `best_effort.rs:133-247`):** Both caches key on text and store origins relative to that text (with `lex_depth_fresh` cloning before `origin.join`), so cached entries cannot leak origins across callers.
- **Additive merge (`UnitHooks::push_with`, `WordHook::additive`, `WordHook::merge`, `UnitPaths::merge`):** `by_eff` carries only additive paths, `same_as`, and `cwds`, never `quoted`/`tilde_literal`/`non_path`/`expanded`, and preserves linear-time deduplication (`m1_52_r10_merging_identical_units_is_linear`, `m1_52_r16_the_merge_holds_only_additive_facts`).
- **Write-redirect path decode (`evaluate.rs:1137-1173`):** `3N + 1` compute and `3N` alloc are charged before allocating `String::with_capacity(n)` and running one `utf8_chunks()` pass; `Cow::Owned` moves into `PathBuf` with `copy = 0`.
