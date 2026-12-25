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

**None became weaker.** The 75 are two cases:
- **35 (7 random lines): a Deny with a rule's name is now a Deny "too large to check".** The branch reads further before its budget ends and meets a size limit. `dev` says the same of all 7 on 256 times the budget. The same happens to 5 lines that `dev` asked about.
- **40 (8 lines, `env -S-S…` 40 times before `ls`, `nohup`, `time` or `nice`): Ask (Exhausted) is now Ask (Unread), and Allow under Full Access.** `dev`'s cost doubles with each `-S`, so no budget settles them there. `dev` allows the same lines with 1 to 12 `-S`. On this branch, every length that was tried from 8 to 100 is allowed under Full Access once the budget is large enough. With `sudo id`, `x sudo id`, `rm -rf /` or a private key behind the `-S`s, no length that was tried from 8 to 100 is allowed, on either budget.

On a call's own budget the lengths 20 to 31, and 60 and more, still run out and ask, while 32 to 40 don't: from 32 on, the list of readings is full and the expansion ends early.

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
| `i48_words_in_no_payload_are_not_quoted` (round 2) | passes on `dev`, fails on round 1's code |
| `i48_an_empty_reading_takes_no_place_at_the_limit` (round 2) | passes: guards the verdicts, and fails without the guard |
| `i48_the_readings_of_an_env_word_are_unchanged` | passes: guards the verdicts |
| `i48_ssh_names_beside_patterns_are_still_counted` | passes: guards the verdicts |
| `i48_a_name_settles_a_pipe_only_when_no_argument_matters` | passes: guards the verdicts |

"Fails" is worked out from the costs measured above, not from running the tests on `dev`. They also don't compile there as they are: `expand_unknown_env_cmd`, `LexCache`, `raw_hit_outside` and `raw_pipe_to_shell` became `pub(super)`, and the first lost its `rec_depth` argument.

The verdict tests hold the old raw-text loops as a reference, and compare every text of four tokens with them.

## Verified (orchestrator, macOS, commit `e3276bd5`)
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
