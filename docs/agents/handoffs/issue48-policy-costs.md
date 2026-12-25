# issue48-policy-costs handoff

Branch `agent/opus/issue48-policy-costs`, issue 48. No contract change. Point 4 is linear for most lines, not all: see "Not covered".

The writer ran only `cargo fmt` and `cargo check`; the verification below was run afterwards by the orchestrator. The figures and comparisons below come from a scratch program (see "How it was checked").

## What changed
1. **`env -Z -S…S`** (`dev/shell.rs`, `expand_unknown_env_cmd`).
   - It works on borrowed words. The words after the option are quoted once per call, and every payload ends in a slice of that text.
   - A reading is compared in place and copied only when it is kept. At most 32 are (`MAX_UNKNOWN_EMIT`, as before).
   - It stops once every list is full and one reading was left out, since the rest could only be left out too.
2. **The list of P1's units** (`dev/mod.rs`, `check_command_noting_cd`) grows through `grow`, as in `check_on_reserve`. A unit the raw text covers takes no room.
3. **`~/.ssh/` names** (`dev/deny.rs`). `raw_hit` and `raw_hit_outside` share `raw_ssh_names`, which reads the text once. A name that starts inside another one ends where that one did, so its bytes aren't read again.
4. **`curl` and `wget`** (`dev/deny.rs`, `raw_pipe_to_shell`).
   - One pass over the separators and pipes: a pipe counts when a downloader's name stands between it and the separator or pipe before it. This is the same rule as "the first pipe after the name".
   - If the name of the command after the pipe settles the answer (`jq`, `tee`, `curl`), nothing after the name is read. Wrappers, shells, interpreters, `make`, `source` and any name with a quote, `$`, backtick or non-ASCII character are read in full, as before.
   - So that this can't drift, `unwrap_reading_steps` and `reads_stdin_as_script` now stop at any name missing from the lists it uses (`shell::unwraps`, `shell::STDIN_SCRIPTS`). A wrapper added without its list entry doesn't work at all, instead of slipping past this check.

## Cost before and after
In compute units. A call has 16,777,216.

| Spot | Input | Before | After |
| --- | --- | --- | --- |
| 1, whole line lexed | 60 `S`, 200 bytes after | 6,432,047 | 2,824,211 |
| | 120 `S`, 200 bytes | 11,969,590 | 3,424,552 |
| | 500 `S`, 200 bytes | 66,017,560 | 7,222,280 |
| | 60 `S`, 800 bytes | 13,707,317 | 5,687,351 |
| 1, the expansion alone (readings) | 60 `S`, 800 bytes | 2,593,768 | 179,030 |
| | 120 `S`, 1,600 bytes | 8,900,978 | 343,142 |
| 3 | 700 `cat ~/.ssh/id_rsa.pub; ` | 11,517,168 | 278,646 |
| | 1,400 | 45,574,268 | 557,246 |
| 4 | 700 `curl x; ` | 3,953,600 | 44,800 |
| | 1,400 | 15,747,200 | 89,600 |
| | 1,400 `curl x \| jq . \| ` | 937,992,720 | 281,400 |
| | 1,400 `curl\|` | 102,356,185 | 243,292 |

**Point 2 costs more, on purpose:** the list was free before. A slot is 312 bytes. The most it can add is about 640 KB (513 units, none covered by the raw text), 8% of the call's 8 MiB.

**Other lines that cost slightly more:** among the lines generated in round 1, at most 9,098 units (0.05% of the budget) for `env` lines and 806 for raw texts. That is no upper limit: those lines had no long words, and round 1's code could add up to about 720,000 units and 600 KB on one (finding 2 below). Not measured again after round 2.

**A line that was already this close to its limit can now run out, and that can weaken its verdict.** It then asks, and M1-67's reserve still matches most of its hard denies, but not a path inside a short-option word (`grep -f.npmrc x`): that one becomes an Ask. After round 2 the largest cost of this kind is point 2's, which the issue asks for.

## Round 2 (after review round 1)
1. **Finding 1 (high): the code is unchanged, because `dev` has the same guard.** `push_bounded_vec` starts with `if val.is_empty() || contains_vec(out, &val, m)` on `origin/dev` (`6a781931`, `dev/shell.rs` line 4518) and on the commit this branch started from. Round 1 only moved the function.
   - Read by hand, `env -Z -` + 31 `S` + ` git nohup` gets the same verdict on both: 32 readings, none left out, Allow under Full Access. The Ask starts at 32 `S`.
   - Without the guard, the empty reading would take one of the 32 places. A reading that is a hard deny today could then be left out, and the line would ask instead.
   - `i48_an_empty_reading_takes_no_place_at_the_limit` fixes this for `nohup` and `exec` at 31, 32 and 33 readings, in all five presets.
   - An Ask as soon as the list is full would be stricter than `dev`. That is a policy decision, not part of this task.
2. **Finding 2 (medium): fixed.** Quoting starts at the first word that a payload takes: the end of the first `-S` value, or the first word after `-C` that isn't an option, an assignment or `--`. With neither, nothing is quoted.
   - The review's example, `tar -cf/dev/sda`, is blocked through P2's reading of the value, which the reserve has too. What the reserve doesn't read is a path in a short-option word, such as `grep -f.npmrc x`. The test covers both.
3. **Finding 3 (low): fixed.** The test of point 2 now also runs the same units with a raw line that holds them.

**Verdict comparison (orchestrator, macOS, `e3276bd5` against `dev` at `643f8a4e`).** A temporary test, not in the repository, wrote the real gate's verdicts for 127,224 generated lines in all five presets: every `-S` and `-C` form 0 to 40 times before 57 tails, lines around the end of the budget, repeated commands, and 24,000 random lines.

| Of 636,120 verdicts | |
|---|---|
| The same | 634,735 |
| An exhausted Ask on `dev` that is now the verdict `dev` gives on 256 times the budget | 1,035 |
| Stricter: an exhausted Ask that is now a Deny | 275 |
| Different in another way (below) | 75 |

**No verdict in this corpus became weaker, apart from the 40 below. That did not hold for all lines:** review round 2 found lines that `dev` stops and `e3276bd5` allowed. The corpus had plain commands behind the `-S`s and single `-S` values, but no command in quotes, or with a backslash, behind nested `-S`s. Round 3 fixes this. These numbers are from before that fix; round 3's are under "Round 3".

The 75 are two cases:
- **35 (7 random lines): a Deny with a rule's name is now a Deny "too large to check".** The branch reads further before its budget ends and meets a size limit. `dev` says the same of all 7 on 256 times the budget. The same happens to 5 lines that `dev` asked about.
- **40 (8 lines, `env -S-S…` 40 times before `ls`, `nohup`, `time` or `nice`): Ask (Exhausted) is now Ask (Unread), and Allow under Full Access.** `dev`'s cost doubles with each `-S`, so no budget settles them there. `dev` allows the same lines with 1 to 12 `-S`. On this branch, every length that was tried from 8 to 100 is allowed under Full Access once the budget is large enough. With `sudo id`, `x sudo id`, `rm -rf /` or a private key behind the `-S`s, no length that was tried from 8 to 100 is allowed, on either budget. **Since round 3 these 40 are an exhausted Ask again** (measured).

On a call's own budget the lengths 20 to 31, and 60 and more, still ran out and asked, while 32 to 40 didn't: from 32 on, the list of readings is full and the expansion ends early.

## Round 3 (after review round 2)
**The finding was right.** Behind enough `-S`s, the reading that holds `"sudo id"` is left out. `dev` reaches it or runs out of budget first; the cheaper expansion finishes, and the check of the words that are left (`unknown_words_could_be_dangerous`) didn't see `sudo` behind the quote. The orchestrator measured Allow under Full Access at 16, 17 and 29 to 32 `-S`s, depending on the tail.

**The rule** (`could_hide_a_command`, `dev/deny.rs`): when a reading was left out, the call asks everywhere (Exhausted) if any word after the first
1. has a character other than a letter, a digit or one of `-_./:,=+@%`;
2. is an option that `env` reads again: a short cluster with `S` or `C`, or a prefix of `--split-string` or `--chdir`;
3. is a short option with more than digits behind its first letter (`-csudo`, `-f.npmrc`);
4. is a long option with such an option after its `=` (`--quiet=-csudo`), or with a second long option and `=` there (`--quiet=--command=sudo`). Round 4 added this point;
5. or is dangerous by `dev`'s own list, also after its first `=`. This part is unchanged.

**Why nothing else can hide a name.** A reading can only make a new word by splitting, unquoting or expanding a text, or by taking a value out of an option. The first needs a character that point 1 stops: a space, a quote, `\` (so `\_`, `\t` and `\c`), `$`, `#`, an operator. The second is points 2 to 4, and the `=` in point 5. Without any of them, each word is what every reading sees, and `dev`'s list judges it as before. Removing the quotes, as the review proposed, is not enough: `-S '-Ssudo id'` and `\_sudo` hide the name without one.

What it does not do: a plain word that `dev`'s list doesn't know (`launchctl` as a word of its own in a line of more than 24 words) is still judged by that list, as on `dev`.

**The same pattern elsewhere.** `settled!` and the early ends in the expansion only skip work after "left out" is noted, so the rule always runs after them. `script` and `flock` payloads go through the same note. The raw-text functions and point 2's list leave nothing out by a limit. Two places in `dev/shell.rs` dropped the note, on `dev` too, and now keep it: the readings of a command word built by a substitution (`$(which env) …`), and the list of at most 64 intermediate commands (`MAX_STEPS`).

**For Pedro to confirm: this is stricter than `dev` under Full Access for some harmless lines.** D-133 keeps `dev`'s Allow for a long `env` line that can't be read, and leaves changing that to Pedro (D-013). Its line (`env -A0 v0 … make`) is still allowed. But a line with more than 24 words behind an unknown option now asks when a word has a space or a quote, for example a commit message. It changes only lines where a reading was left out.

### Verdict comparison (orchestrator, macOS, round 4 against `dev`)
**The same corpus as in round 2**, 636,120 verdicts, on round 4's code (`e417d31e`). Round 3's code (`a55e821c`) gave the same verdict on every line. Both programs ran at the same time, with one fake home in a folder of its own:

| Change from `dev` | |
|---|---|
| Allow to an exhausted Ask, under Full Access (lines with 26 or more `-S`-like words among them) | 2,059 |
| An exhausted Ask to a Deny | 54 lines in each preset |
| An exhausted Ask to Allow, under Full Access | 8 |
| A Deny to anything weaker | **0** |
| A Deny with another reason ("too large to check") | 5 lines in each preset |
| Another reason for the same Ask | 33,838 |
| The same | 599,920 |

The 8 are lines that `dev` allows too when its budget reaches: 6 repeat `wget x || ` (allowed on a larger budget), and 2 repeat `$HOME/.ssh/x.pub`, a public key, 400 times (`dev` allows the same lines with 1 to 200).

**A new corpus**, 41,364 lines in five presets, also on round 4's code. No verdict is weaker than on `dev`:
- **Hidden commands** (`-S '-S "sudo id"'`, `\_sudo`, `s\udo`, `-Ssudo id` and others) behind every `-S` and `-C` form, 0 to 40 times. Under Full Access 2,392 lines go from Allow to an exhausted Ask, and in each preset 365 go from an exhausted Ask to a Deny.
- **Hidden behind an option's `=`** (`script -Z … --quiet=-csudo f`, and the same with `env`, `nice`, `flock` and `env script`): 277 lines go from Allow to an exhausted Ask under Full Access.
- **The price:** 8,892 ordinary lines, with 0 to 100 further words, now also with clusters such as `ls -la`, `tar -xzf a.tgz` and `gcc -Wall -O2 a.c`, and `./configure --cflags=-Wall`. **172 newly ask under Full Access.** All 172 begin with `env -Z` (an option the engine doesn't know) and have 25 words or more, `env -Z` included. None of the lines with `env`, `env -i`, `env -u X`, `env A=1`, `env -S`, `env -v`, `env -P /bin`, `env -0`, `nohup env` or `xargs env` does. Round 3 was measured on fewer kinds of lines, without the clusters: 96 of 3,640. The orchestrator is asking Pedro.

### Two lines that a first run showed as weaker
In a first run, two lines that `dev` denies were an exhausted Ask in every preset. They are `env -Z A=<120,000 a> --chdir=/d` and `… --chdir /d`, each before a `grep` of a credential file. A third line, `env -Z A=<40,000 a> --chdir /d`, moved from an ordinary Ask to an exhausted one in the same run.

**Round 3 adds no cost to them.** `shell.rs` of `e3276bd5` and of `a55e821c`, side by side in a scratch program, charge exactly the same units and bytes for 96 lines of this kind, and note nothing as left out. Without a note, the new check doesn't run. These are the only code paths round 3 changed. `i48_a_line_with_nothing_left_out_costs_what_it_did` keeps it so.

**What differed is the folder the comparison ran in**, and the run above settles it: in the same folder, both versions deny the two lines in every preset. The first run compared `dev`'s results of the evening before with new ones. Each call's budget also pays for `build_protected_set`, which lists every folder above the home folder (`folded_spellings`). The fake home was in the session's scratch folder, which filled up between the runs: of the files there now, 356 existed at the time of the `dev` and round 2 runs and 568 at the time of round 3's. The 212 more cost at least 62,000 bytes, 0.7% of a call's 8 MiB: the list doubles at 512 entries (32,768), and each entry is copied and kept (about 137). These three lines were that close to the end of the budget.

The numbers of files and bytes are worked out from the code and the files' dates, not measured.

It is so on `dev` too: how much of a line fits the budget depends on how many files lie beside the home folder's ancestors.

**Where a reading was left out**, the new check adds about one unit for each byte of the words noted. The two notes that round 3 no longer drops (`$(which env) …`, more than 64 intermediate commands) also cost a copy of the command's words and the check of them.

## Round 4 (after review round 3)
All three findings were right.

1. **`MAX_STEPS`: fixed.** `unwrap_steps` now says whether a step was left out, and only then is the note made. Exactly 64 steps no longer count.
   - Only an `env` step counts, since the caller reads no other step any further. The others change nothing when they are left out.
   - The comparison with earlier notes and the growth of their list are charged now.
   - **Cost:** nothing until the list is full. With 64 steps kept and none left out, each further step has its first word read, and an `env` step is compared with the kept ones. That can't be free: only the comparison tells a repeated step from a new one. On the test's line of 64 steps it is 12 units out of 6,517,398, and no memory.
2. **A value after `=`: fixed**, as point 4 of the rule above. It holds for long options only: point 3 already covers short ones, and no reading splits any other word there. `x=1`, `--color=no`, `CFLAGS=-O2`, `CFLAGS=-Wall`, `--message=text` and `--env=A=1` don't ask because of it. `--a=--b=…` counts by itself, so the work doesn't grow with the number of `=`.
3. **Tests: added** (see "Tests").

**Which harmless lines newly ask under Full Access, compared with round 3:** only lines where a reading was left out, such as `env -Z` with more than 24 words, and only when they have a long option whose value is an option too:
- a short one with more than digits behind its letter, or with `S` or `C`: `--cflags=-Wall`, `--opt=-C`;
- a long one with its own `=`: `--build-arg=--x=y`;
- `--chdir`, `--split-string` or the start of one: `--x=--c`.

The rule doesn't know which wrapper an option belongs to, so it also asks for long options that no wrapper has.

Lines with exactly 64 steps are no longer noted as left out, so they no longer ask for that alone under Full Access. See "Round 5" for such a line.

**How it was checked.** `cargo check`, and the scratch program again, with `shell.rs` of `e3276bd5` and of `a55e821c` against this one:
- 300,000 random lines of wrappers: the same units, readings, reasons and notes, and exactly the same charges. None of them reached 64 steps (round 3's code would have charged differently), so they show that ordinary lines didn't change, not that the new code at the limit is right. Only the test's lines of 61 to 65 steps cover that.
- The test's line has no note with 64 steps and one with 65. Round 3's code notes both, round 2's neither.
- 12 wrappers before `$(which env)` and 16 to 40 `-S`: noted now and in round 3, not in round 2.

It runs the lexer only, not the word check in `deny.rs` or the gate.

**A rule not kept:** round 4 allowed edit tools only. One small scratch program (`one.rs`, not committed) was written and changed with shell heredocs and a Python script, with test lines in it. They name no credential file, and none was run as a command. The repository files were changed with the edit tools and `cargo fmt` only.

**Verified by the orchestrator** at `e417d31e`: `cargo fmt` and clippy are clean, and every `atrium-core` test passed but `i48_steps_are_noted_only_when_one_is_left_out`. Its lexer part passed for 64 steps, but it also expected an Allow under Full Access, and the gate says `Deny`, "too large to check". By the orchestrator's finding that is a size limit, not the budget.

The expected verdict was wrong, not the code. The orchestrator asked the real gate for 90 lines of this form, on `dev` and on this branch, with 1 to 5 texts and 1 to 11 `nohup`, and both agree on all of them:
- with 4 texts, both allow up to 7 `nohup`, then ask;
- with 5 texts and 9 or 11 `nohup`, both deny as too large.

After that the test checked only what the lexer notes, and that the budget isn't spent. Round 5 brought the verdicts back with another spelling.

**The test of the lexer alone, verified by the orchestrator** at `41346a76` (macOS): `cargo fmt` and clippy are clean, and `atrium-core` has 1,005 tests passed, 0 failed, 1 ignored. Both rounds of the test, 64 and 65 steps, ran.

An earlier run at `36764bdb`, with the same code, ran beside the verdict comparison and failed three older tests on their time limits only: the two of `adversarial_fuzz.rs` (191 s and 256 s) and `pipe_to_shell_fan_out_is_linear_and_denied` (3.3 s). Alone, the whole `adversarial_fuzz` binary takes 57 s and `policy` 9 s.

**Seen on the way, as on round 2's code:** behind `$(which env)`, a text in quotes inside another one is split at its spaces: `$(which env) -S '-S "x y"'` gives a command named `"x`. With nothing left out, no rule sees the name. With 12 wrappers in front, no other reading shows it either. It looks like the `env -S` forms of issue #109; I didn't look further.

## Round 5 (after review round 5)
Tests and this file only. In `shell.rs`, `Steps` and `MAX_STEPS` became `pub(super)` for a test; nothing it does changed.

1. **A line shows what the `MAX_STEPS` note does to a verdict.** The test of round 4 now writes `--split-string=` for `-S`. The steps are the same, but each such word counts once towards the size limit, not 64 times, so the line isn't too large. The orchestrator asked the real gate:

   | Steps | `dev`, Full Access | This branch, Full Access | Home, both |
   | --- | --- | --- | --- |
   | 64 | Allow | Allow | Ask |
   | 65 | Allow | Ask, a step was left out | Ask |
   | 66 | Ask | Ask | Ask |

   The test checks the first two rows in every preset, and that an Ask is an Ask, not a Deny. It keeps the check that the lexer's budget isn't spent. The scratch program, with the new spelling, gives no note with 64 steps and one with 65, for 6.5 and 6.8 of the 16.8 million units.
2. **The number of words** in "The price" was wrong: 25 or more, not 22.
3. **A repeated `env` step** once the list is full is not left out. No test covered that; `i48_a_repeated_step_is_not_left_out` asks `Steps` directly.

**Verified by the orchestrator** at `ec400bae` (macOS): `cargo fmt` and clippy are clean, and `atrium-core` has 1,006 tests passed, 0 failed, 1 ignored. `Steps::takes` was broken in five ways, and the tests of this issue caught each: never noted; noted for every `env` step once the list is full; noted for steps that aren't `env`; one step early; one step late.

## How it was checked
This is round 1; the program has not been run on round 2's code. A scratch program (not in the repository) holds `shell.rs` whole and the raw-text functions of `deny.rs`, from `dev` and from this branch, on a stub budget:
- 12 million generated raw texts: the same answers, of which 1.86 million were `~/.ssh/` or credential hits and 127,000 pipe hits.
- 500,000 generated lines with `env`, `command`, `script`, `flock` and `find -exec`: `shell::lex` gave the same units, readings, reasons and "unbounded" notes.
- The new tests ran there too and passed, except the one for point 2 and the four whole-pass lines at the end of `i48_the_readings_of_an_env_word_are_unchanged`.

It doesn't cover `words.rs`, the rest of `deny.rs`, or the gate.

## Tests
All in `dev/tests.rs`:

| Test | Without the fix |
| --- | --- |
| `i48_the_readings_of_an_env_word_share_the_words_after_it` | fails |
| `i48_the_list_of_p1s_units_is_charged_as_it_grows` | fails (checked with `dev`'s `mod.rs`) |
| `i48_repeated_ssh_names_are_read_once` | fails (its cost part) |
| `i48_repeated_downloads_are_read_once` | fails (its cost part) |
| `i48_a_command_in_a_reading_left_out_never_passes` (round 3) | fails on round 2's code, by the orchestrator's measurements |
| The same, its lines from round 4 (they pass): | |
| `-C d` | fails without `C` in the short options of `option_could_hide_a_command` |
| `--split-string x`, `--spl x`, `--chdir d`, `--ch d` | fail without its check of the two long names |
| `--quiet=-csudo`, `--shared=-csudo` | fail without its look behind the `=` |
| `--quiet=--command=sudo` | fails without the check of a second `=` |
| `--quiet=--c=sudo` | fails only without both, since `--c` also starts `--chdir` |
| 12 `nohup` before `$(which env) -S…` | fail when `lex_depth_uncached` drops the note again (`unwrap_readings`) |
| `i48_steps_are_noted_only_when_one_is_left_out` (round 4, verdicts from round 5) | with 64 steps: fails on round 3's code (`>= MAX_STEPS`). With 65: fails without the note |
| `i48_a_repeated_step_is_not_left_out` (round 5) | fails when `Steps::takes` sets `left_out` for every `env` step once the list is full, without `holds_words`; also when it doesn't ask for `env`, or never sets it |
| `i48_a_line_with_nothing_left_out_costs_what_it_did` (round 3) | passes: guards the cost |
| `i48_words_in_no_payload_are_not_quoted` (round 2) | passes on `dev`, fails on round 1's code |
| `i48_an_empty_reading_takes_no_place_at_the_limit` (round 2) | passes: guards the verdicts, and fails without the guard |
| `i48_the_readings_of_an_env_word_are_unchanged` | passes: guards the verdicts |
| `i48_ssh_names_beside_patterns_are_still_counted` | passes: guards the verdicts |
| `i48_a_name_settles_a_pipe_only_when_no_argument_matters` | passes: guards the verdicts |

"Fails" is worked out from the costs measured above, not from running the tests on `dev`. They also don't compile there as they are: `expand_unknown_env_cmd`, `LexCache`, `raw_hit_outside` and `raw_pipe_to_shell` became `pub(super)`, and the first lost its `rec_depth` argument.

The verdict tests hold the old raw-text loops as a reference, and compare every text of four tokens with them.

## Verified (orchestrator, macOS, commit `a55e821c`)
Format and clippy are clean. `atrium-core`: 1,003 tests passed, none failed, 1 ignored. `i48_a_command_in_a_reading_left_out_never_passes` is among them.

At `a9d82352`, with the test for the cost: 1,004 passed. For round 4, see its section.

## Verified (orchestrator, macOS, commit `e3276bd5`, before round 3)
Format and clippy are clean. `atrium-core`: 1,002 tests passed, none failed, the new ones of round 2 among them.

## Verified (macOS, commit `f3b324d3`, before round 2)
- `cargo fmt --all --check` and `cargo clippy -p atrium-core --all-targets -- -D warnings`: clean.
- `cargo test -p atrium-core`: 999 passed and one failed, `pipe_to_shell_fan_out_is_linear_and_denied`: its last part has a limit of 2 seconds and took 3.5 while other builds ran. Repeated side by side with `dev`'s code, five times each at a load average of 25 to 28, it passed every time in both: 1.5 to 3.5 s for the whole test here, 1.5 to 3.7 s on `dev`.
- All seven `i48_` tests pass, those that had never run included. With `dev`'s `mod.rs`, the test for point 2 fails and the other six pass.
- Linux: only in CI.

## For the verification task
From the worktree, with its own build folder:
- `env CARGO_TARGET_DIR=/Users/pedro/.t-48 cargo fmt --all -- --check`
- `env CARGO_TARGET_DIR=/Users/pedro/.t-48 cargo clippy --locked --workspace --all-targets -- -D warnings`
- `env CARGO_TARGET_DIR=/Users/pedro/.t-48 cargo test --locked -p atrium-core --lib i48_`
- `env CARGO_TARGET_DIR=/Users/pedro/.t-48 cargo test --locked -p atrium-core --no-fail-fast`
- `env CARGO_TARGET_DIR=/Users/pedro/.t-48 cargo test --locked --workspace --no-fail-fast`

To watch for: an older test that expects the Ask of a spent budget may now get the line's real verdict. I found none by searching, but could not run them.

`/Users/pedro/.t-48` can be deleted afterwards.

## Not covered
- **A pipe into a command whose arguments matter, repeated in one segment**, still reads the rest of the segment each time: 350 `curl x | sh f | ` (5.6 KB, no `;`, `&` or newline) cost 58,641,124 units before and 56,715,074 now, and 700 cost four times that. The same goes for a wrapper (`| env …`) or a quoted name (`| 'x'`). The answer depends on every later word (`-s` anywhere makes it a hit), so a cheaper reading means rewriting `unwrap` and `reads_stdin_as_code`. The line runs out and asks, as before.
- **The issue's own `env` line, with 100 KB of words, still asks.** Each of the 32 readings kept is a command of its own, with its own copy of the words, and each is lexed and checked after the expansion. That is about 4,800 units per byte (12,300 before). With 60 `S`, the lexer alone now fits the budget up to about 3 KB of words, against about 1 KB before. Up to 32 `S`, each one more still adds a reading.

- **Two quoted `-S` words are still quadratic**, as on `dev` (found by the review; the orchestrator opens an issue):
  - `env -Z '-S;S;S;…;S' <20 words of 1 KB>`: every `S` gives the same reading, `S` and the words after it. The list never fills, so each value is lexed and each reading compared again.
  - `env -Z '-S S S … S'`: all but the last 24 or so readings have more than 24 words (`MAX_UNKNOWN_STARTS`). They are lexed and then left out, so the list doesn't fill either.

## Found on the way, already on `dev`
- **`env -Z -S-S-S…`**: each `S` opens an expansion inside the last, five levels deep, so the cost grows much faster than the line: 12 of them cost 5,925,690 units before and 1,351,969 now. With enough of them the lists fill and it stops early (60 cost 1,248,682). In between it can still run out and ask; I didn't measure where.
- `contains_vec` and `contains_str` (`dev/shell.rs`) charge as if every kept text were read whole, though texts of different lengths are told apart at once. For 32 readings that is a large part of what is left in point 1.
