# issue109-nested-env review, round 4 (Neon)

## Verdict
**request changes** — round 3's `folders_are_known` rework is solid, but the command-carrying-option rework in `read_env_options` and `may_carry_a_command` still leaves three concrete bypasses where an always-blocked command gets **Allow under Full Access** (and weakens `Ask:Exhausted` on the same command without the moving variable).

- **On `UNKNOWN_COMMAND_ASKS`:** with `false`, nothing gets weaker than on `dev` (`check_as_before` runs unchanged first, and `check_env_texts` only adds hits, asks, and `changes_dir`). Code that would then have no use:
  - the `UNKNOWN_COMMAND_ASKS && !unset && w.starts_with(VAR)` branch and the entire `unset: bool` parameter of `unknown_command_asks` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3760-L3765));
  - `opaque |= *moved && unknown_command_asks(&v, unset);` inside `if vanishes(&v)` in `value!()` ([shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4333)) — for a vanishing word, `var_fills_a_name(&v)` is only true on `VAR_AGAIN`, which line 4330 already checks;
  - `folders_are_known` / `LexCache::folders` / `split_env_text`'s `folders` flag would no longer be needed to keep `env -S '${HOME}/bin/tool x'` Allow (only to avoid `Unset` treating `${HOME}/bin/tool` as a possible `=` assignment before a later `x${Y}.js` or saving the `Unset` pass).
- **Not a finding (D-P003):** `env -S 'timeout ${NOPE} 5 grep -f.ssh/id_r${S}a x'` and `env -S 'timeout ${NOPE} 5 tar -cf/dev/s${D}a x'` get Allow because `dev` already allows `grep -f.ssh/id_r$Sa x` and `tar -cf/dev/s${D}a x` without `env -S`.

## Findings

### 1. `read_env_options` only checks `may_carry_a_command` on long options (`&& long`), allowing `script -ac…` and `flock -uc…` clusters in `doubt` (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4393-L4402) (`read_env_options`)
- **Cases (GNU, FreeBSD, Apple `env` + util-linux `script`/`flock`, with `PATH` set, `NOPE` unset, `U=u`, `C=c`, `X=su` or `X="rm -rf /"`):**
  - `env -S '-u${PATH} -u FOO -u${NOPE} X script -acs${U} f'` (runs `script -acsu f` -> `su`, `privilege-escalation`)
  - `env -S '-u${PATH} -u FOO -u${NOPE} X script -ac${X} f'` (runs `script -ac "rm -rf /" f` -> `rm -rf /`, `destructive-rm`)
  - `env -S '-u${PATH} -u FOO -u${NOPE} X script -a${C}s${U}do f'` (runs `script -acsudo f` -> `sudo`, `privilege-escalation`)
  - `env -S '-u${PATH} -u FOO -u${NOPE} X flock l -ucs${U}'` (runs `flock l -ucsu` -> `su`, `privilege-escalation`)
- **Trace (`env -S '-u${PATH} -u FOO -u${NOPE} X script -acs${U} f'`):**
  - Without `-u${PATH} -u FOO -u${NOPE} X`, `env -S 'script -acs${U} f'` **Asks** (`Ask:Exhausted`, because `unwrap_checked_at` rewrites `script` to `["sh", "-c", "s${U}"]`, making `!words.ends_with(&eff)` true).
  - With the two glued `-u` values:
    - `AsBefore` stops at command `"X"` -> **Allow**.
    - `Kept` sets `doubt = true` on `"-u${NOPE}"`. On `w = "-acs\u{FDD0}U\u{FDD2}"`, `before = "-acs"`, `option = true`, `long = false`, and `value = before.contains(['u', 'C', 'P', 'a', 'S', 'L', 'U'])` is **`true`** because `'a'` (for `script --append`; `'u'` for `flock --unlock`) is also an `env` option letter. Line 4401 checks `(doubt && long && may_carry_a_command(&w))` — because `long` is `false`, `text` is `false`, so `opaque` stays **`false`**. `expand_unknown_words` checks `["script", "-acs${U}", "f"]` -> `["sh", "-c", "s${U}"]` (`unbounded = false`, no hard deny) -> **Allow**.
    - `Unset` strips `"-u${PATH}"` to `"-u"`, consumes the second `"-u"`, and stops at command `"FOO"` (`opaque = false`) -> **Allow**.
- **Fix:** Drop `long &&` at [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4401) (`(doubt && may_carry_a_command(&w))`), or track whether `flock`/`script` appeared in `out` (like `carried` in `read_env_argv`, if `-u${A} -u${B} -u${C} node x.js` should keep Allow). Add `"-acs${U}do"`, `"-ac${X}"`, `"-a${C}s${U}do"`, and `"-ucs${U}do"` to `carriers` in `in_doubt_no_blocked_command_passes`.

### 2. `read_env_options` misses `$IFS` and brace-splitting (`{…}`) in shell command texts in `doubt` (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4404-L4406) (`read_env_options`)
- **Cases (GNU, FreeBSD, Apple `env`, with `PATH` set, `NOPE` unset, `U=u`, `D=x`):**
  - `env -S '-u${PATH} -u FOO -u${NOPE} X script f -c "s${U}do\$IFS/a/${D}/b"'` (runs `sh -c 'sudo$IFS/a/x/b'` -> `sudo /a/x/b`, `privilege-escalation`)
  - `env -S '-u${PATH} -u FOO -u${NOPE} X flock l -c "s${U}do\$IFS/a/${D}/b"'` (same)
  - `env -S '-u${PATH} -u FOO -u${NOPE} X sh -c "s${U}do\$IFS/a/${D}/b"'` (same, on POSIX `sh`/`bash`/`dash`)
  - `env -S '-u${PATH} -u FOO -u${NOPE} X bash -c "{s${U}do,/a/${D}/b}"'` (and `zsh -c`; brace-expands to `sudo /a/x/b`, `privilege-escalation`)
- **Trace (`env -S '-u${PATH} -u FOO -u${NOPE} X script f -c "s${U}do\$IFS/a/${D}/b"'`):**
  - Without `-u${PATH} -u FOO -u${NOPE} X`, `env -S 'script f -c "s${U}do\$IFS/a/${D}/b"'` **Asks** (`Ask:Exhausted`, `!words.ends_with(&eff)`).
  - With it, `Kept` enters `doubt = true` and reaches `w = "s\u{FDD0}U\u{FDD2}do$IFS/a/\u{FDD0}D\u{FDD2}/b"`. `unknown_command_asks(&w, false)` calls `var_fills_a_name(&w)`, which only inspects `w.rsplit_once(VAR_END)` (`tail = "/b"`, non-empty basename) and returns `false`. Line 4405 checks `w.contains(|c: char| c.is_whitespace() || ";|&<>()`".contains(c))`, which omits `$`, `{`, and `}` (and quotes) — so `opaque` stays **`false`**. `AsBefore` stops at `"X"`, `Unset` stops at `"FOO"` -> **Allow under Full Access**.
- **Fix:** At [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L4405), match `could_hide_a_command`'s allowlist rather than a partial metacharacter denylist — e.g., mark `opaque` in `doubt` when `w` contains any char (outside `VARS`/`VAR_END`) other than `c.is_alphanumeric() || "-_./:,=+@%".contains(c)` (which keeps `--config=${X}` and `src/${DIR}/x.js` Allow while catching `$`, `{`, `}`, quotes, `~`, and whitespace).

### 3. `wrapper_opts("flock")` omits `-v` (`--verbose`), so `may_carry_a_command` misses `-v${X}` behind a wrapper's moving variable (Allow under Full Access)
- **Where:** [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2406-L2420) (`wrapper_opts("flock")`) and [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L3775-L3777) (`may_carry_a_command`)
- **Cases (util-linux `flock`, whose `getopt_long` string includes `-v`/`--verbose`, with `NOPE` unset and `X=csu`):**
  - `env -S 'flock -w ${NOPE} 1 l -v${X}'` (runs `flock -w 1 l -vcsu` -> `sh -c su`, `privilege-escalation`)
  - `env -S 'timeout ${NOPE} 5 flock l -v${X}'` (runs `timeout 5 flock l -vcsu` -> `sh -c su`, `privilege-escalation`)
- **Trace (`env -S 'flock -w ${NOPE} 1 l -v${X}'`):**
  - Without `${NOPE}`, `env -S 'flock -w 1 l -v${X}'` **Asks** (`Ask:Exhausted`, because `flock` sees unknown `-v` after `l`, setting `unknown = true` -> `opaque = true`).
  - With `${NOPE}`:
    - `AsBefore` stops at command `"l"` -> **Allow**.
    - `Kept` gets `command = 5` (`"l"`), `unknown = false`, `first = Some(3)` (`"${NOPE}"`), `carried = true`. On `"-v\u{FDD0}X\u{FDD2}"`, `may_carry_a_command` checks `'v'` against `["sexnuoFhV", "adeFfkpqrwhV"]` (`wrapper_opts("flock")` lists `"--verbose"` in `long_flags` at line 2416, but omits `'v'` from `flags` at line 2407) -> returns **`false`**, leaving `opaque = false`. Then `entry` strips `${X}` to `"-v"`, which passes `could_hide_a_command` (`flags.chars().skip(1)` is empty) and `unknown_tok_dangerous` -> **Allow**.
    - `Unset` also strips `"-v\u{FDD0}X\u{FDD2}"` (`k = 6 <= read_to = 6`) to `"-v"` -> `["env", "flock", "-w", "1", "l", "-v"]` -> **Allow**.
- **Fix:** Add `'v'` to `flock`'s short `flags` in [shell.rs](../../../crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs#L2407) (`"sexnuoFvVh"`). Add `"-v${X}"` to `carriers` in `in_doubt_no_blocked_command_passes`.

## Already on dev
- `flock l -vcsu` (missing `'v'` in `wrapper_opts("flock").flags`, plus `expand_unknown_words` only matching `w.ends_with('c')` and not attached `-vcsu`).
- `env -i tar -cf/dev/sda x`, `env A=1 tar -cf/dev/sda x`, `eval 'tar -cf/dev/sda x'`, substituted options (`env "$(echo -S)" 'sudo id'`), and user Deny rules on commands nested inside `env -S`: unchanged from `dev` and documented in the handoff.

## Checked and fine
- **Round 3 Finding 1 (`folders_are_known`):** Cleanly inverted and sound. `cache.folders` is only set for the first top-level command (`raw_pos.is_empty() && !derived`), with no assignments (`b.assignments.is_empty()`), outside any compound construct (`b.compound.is_empty()`), no `(` anywhere in `line`, only `$NAME`/`${NAME}`/`$?`/`$_`/`$'…'`/`$"…"` expansions (`only_names`), `env` immediately before `-S`/`-vS`/`--split-string`, no `=` or `env`/`xargs` before it, and consumed once by `std::mem::take` (both entering `read_env_argv` so `find -exec` never inherits it, and on the first `split!` so nested/second `-S` texts never inherit it). All round-3 lines and neighbours now ask; nothing that can change `HOME` or `PWD` to an option/command gets `folders_are_known == true`.
- **Round 3 Finding 2 (partially fixed):** `--command=…`, `--com=…`, `--c=…`, `--${X}`, and space-separated texts behind `flock`/`script`/doubt are now caught; only the three gaps above remain.
- **No weakening vs `dev` / `d7731c31`, cost, early ends, tests, owned paths:** `mod.rs` and `deny.rs` are untouched since `d7731c31`; `folders_are_known` charges before scanning with zero allocations (cheaper than `known_folders`); `may_carry_a_command` and `carried` are linear with zero allocations; `a_folder_is_known_only_in_the_first_command` and the expanded `in_doubt_no_blocked_command_passes` are deterministic and leak-free; handoff descriptions and test counts (19 in [issue109_nested_env.rs](../../../crates/atrium-core/tests/issue109_nested_env.rs)) match the code; only owned paths changed.
