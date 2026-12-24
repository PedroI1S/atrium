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

**Other lines that cost slightly more:** at most 9,098 units (0.05% of the budget) among 500,000 generated `env` lines, and 806 among 12 million raw texts.

A line that was already this close to its limit can now run out. It then asks, and its hard denies are still matched on M1-67's reserve. Nothing gets weaker.

## How it was checked
A scratch program (not in the repository) holds `shell.rs` whole and the raw-text functions of `deny.rs`, from `dev` and from this branch, on a stub budget:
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
| `i48_the_readings_of_an_env_word_are_unchanged` | passes: guards the verdicts |
| `i48_ssh_names_beside_patterns_are_still_counted` | passes: guards the verdicts |
| `i48_a_name_settles_a_pipe_only_when_no_argument_matters` | passes: guards the verdicts |

"Fails" is worked out from the costs measured above, not from running the tests on `dev`. They also don't compile there as they are: `expand_unknown_env_cmd`, `LexCache`, `raw_hit_outside` and `raw_pipe_to_shell` became `pub(super)`, and the first lost its `rec_depth` argument.

The verdict tests hold the old raw-text loops as a reference, and compare every text of four tokens with them.

## Verified (macOS, commit `f3b324d3`)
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

## Found on the way, already on `dev`
- **`env -Z -S-S-S…`**: each `S` opens an expansion inside the last, five levels deep, so the cost grows much faster than the line: 12 of them cost 5,925,690 units before and 1,351,969 now. With enough of them the lists fill and it stops early (60 cost 1,248,682). In between it can still run out and ask; I didn't measure where.
- `contains_vec` and `contains_str` (`dev/shell.rs`) charge as if every kept text were read whole, though texts of different lengths are told apart at once. For 32 readings that is a large part of what is left in point 1.
