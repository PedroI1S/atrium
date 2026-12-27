# issue109-nested-env review, round 13 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**request changes**

Round 12's three findings are closed. Three lines that `env` runs as a blocked command still get an Allow under Full Access (findings 1 to 3), all in or beside the code that this rework added. Finding 4 is a wrong statement about what asks. I ran nothing: every result below comes from reading the code, and the `env` behaviour comes from what I know of its sources and of the shell.

## Findings

### 1. A text in backticks is noticed only when the cut word is the command

- **Where:** `crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs:4075` (`out.last()…split('`')`).
- **Case:** ``env -S "-u `printf %s N` sudo id"``. The shell puts `N` there, so `env` gets `-u N sudo id` and runs `sudo id`. **Allow.**
- **Trace:**
  - `AsBefore`: blank split gives `-u`, `` `printf ``, `%s`, `` N` ``, `sudo`, `id`. `-u` takes `` `printf ``, and the command is `%s`. The same text read as a shell line (the code-text reading) has `-u` as its command. So there is no deny.
  - `Kept`: `split_text_at` has no rule for backticks and gives the same six words. `read_env_options` gives `-u` the value `` `printf `` and stops at `%s`. In `read_env_argv`, `%s` is no `env` and no wrapper, so the `!gone` branch looks only at `%s`: no backtick, one part, odd, `opaque = false`.
  - No variable, so there is no later reading.
- **Neighbours:** `-i`, `-C` and `-P` in front in the same way, a wrapper behind them (``-u N nice -n `printf %s 5` sudo id``), and any substitution of three words or more. The two-word form of the test (`` `which sudo` ``) and ``-u `echo N` sudo id`` do ask.
- **Also wrong in the handoff (row 14):** "at the command or in an assignment before it" asks. In ``env -S "A=`date -u +%s` node x.js"`` the reading stops at `-u`, which has no backtick, so it passes.
- **Fix:** look at every word that the reading has taken, not only the last: `opaque |= state.split && out.iter().any(|w| w.split('`').count() % 2 == 0)` (charged). `out` holds the options, their values and the assignments up to the command. It does not hold the words behind it, so ``make -j`sysctl -n hw.ncpu` `` still passes. Add rows for `-u` and for a three-word substitution.

### 2. The `$(…)` run does not end where the shell ends it

- **Where:** `shell.rs:3687-3697` (the parenthesis count) and `shell.rs:3698-3785` (quotes, `\` and `#` are still read inside the run).
- **Cases, all Allow.** In each, the shell's substitution prints `N`, so `env` runs `sudo id`. Written without `env -S` (`env -u $(printf N '(') sudo id`), the shell lexer reads them correctly.
  - a. `env -S "-u $(printf N '(') sudo id #)"`: ends too late.
  - b. `env -S "-u $(printf N '\') sudo id"`: an `env` quote that never closes.
  - c. `env -S "-u $(printf N ')' x) sudo id"`: ends too early.
- **Trace:**
  - a. The count takes the quoted `(`, so the run goes to the last `)`. Blanks do not split in it, and `#` does not start a word there. `Kept` gets two words, `-u` and `$(printf N ( ) sudo id #)`. `-u` takes the second one and no command is left. `env` itself sees `-u N sudo id #)` and ends the text at `#`.
  - b. The run ends at the right place, but the splitter still reads the quotes in it. In `'\'` the arm `(Some('\''), '\'')` keeps the quote open, so ` sudo id` joins the same word. `-u` takes it all.
  - c. The count stops at the quoted `)`. Then ` x)` splits: `-u`, `$(printf N ))`, `x)`, `sudo`, `id`. The command read is `x)`.
  - `AsBefore` in all three: `-u` takes `$(printf`, and the command is `N`. The text as a shell line has `-u` as its command. No variable, so there is no later reading.
- Round 11 allowed these too: nothing is weaker. But the handoff says "A `$(…)` outside `'…'` is one word now. That is safe", and it is not. A `\(`, a comment and a `case` pattern mislead the count in the same way.
- **Fix:** find the end with the shell's own scanner (`scan_paren`, which `find_substitutions` uses). Copy the whole run into the word as it stands, and go on behind it, so no quote, `\` or `#` in it is read as `env`'s. `env` never sees the body: the shell replaces it, or `env` refuses the `$(`. An end that is not found should ask. This also removes `in_run`, `run_end` and `no_end`.

### 3. `older_gnu_differs` trims a blank that older GNU `env` keeps as `-u`'s value

- **Where:** `shell.rs:3654-3660` (`text.trim_matches(is_env_blank)`).
- **Case:** `env -S '-S "-u\r"' sudo id`. On GNU 8.30 to 8.32 the inner text is the one word `-u<CR>`: `-u` with the value `<CR>`. `unsetenv` accepts it, and `sudo id` runs. **Allow.**
- **The same** with a real newline: `env -S '-u⏎' sudo id` (⏎ is the newline), also `\v` and `\f`, and `-iu`.
- **Trace:**
  - `AsBefore`: the second `-S` takes `"-u\r"`, quotes and all, as one word, which is then the command. In the newline form, the blank split gives `-u`, which takes `sudo`. No deny.
  - `Kept`: the outer text gives `-S` and `-u<CR>` (the escape puts the character in the word). The outer call of `older_gnu_differs` sees no such character in its own text. The inner `split!` gives `["-u"]`. In `older_gnu_differs` the text is trimmed to `-u`, which equals `words`, so the answer is false. `-u` takes `sudo`, and the command is `id`.
- "Blanks at either end join no words" is true, but a blank at the end stays glued to the last word, and behind `-u` that changes what the next word of the line is.
- **Fix:** keep the trailing blanks when the last word of `words` is a single-dash cluster that ends in `u`. `env -S 'node x.js\n'` still passes. Add the two lines to `a_blank_that_older_builds_keep_asks`.

### 4. A second variable asks also when a `/` stands before it

- **Where:** `shell.rs:3875-3877` (comment) and `shell.rs:3886-3887`; handoff row 13 and the table of rules (line 131).
- **Case:** `env -S '${PREFIX}-tools/${SUB}/gcc x.c'` asks. The comment says a second value may hold the blanks "if no `/` stands before it", and row 13 lists only lines "with no `/` between them".
- **Trace:** `behind` is `-tools/${SUB}/gcc`. It does not *start* with `/`, and it has a variable, so `text` is true and `before` is empty.
- This is an ordinary line that newly asks and is in no list for Pedro.
- **Fix:** correct the comment, row 13 and line 131 to "unless a `/` comes right behind the variables", and put this example in row 13. I would not narrow the code: `${B}S-C/${C}/x` with a blank in `C` has a `/` before the second variable and still runs what `C` holds.

## Already on dev

- `env --unset sudo id` on macOS, and `env --unset sudo env -S 'echo hi'` (issue 134).
- `bash -c '"c"url …' | sh`.
- `env -S '${A} make sudo id'` with `A=-u`, and the same with a substitution in `make`'s place: D-P003 and D-P019, settled.

## Checked and fine

- **Round 12, finding 1:** `carried` asks `program_of`, so `"$(which script)"` and `"$(echo flock)"` count.
- **Round 12, finding 2:** `is_a_text` covers the six blanks, `\` and both quotes. `${B}Srm\r-rf\r/etc`, `${B}Srm${C}/etc`, `${A}${B}S"sudo id"`, `${A}${B}Ssudo`, `${B}S${C}`, `${B}S${C}/x` and `-${B}${C}` all ask by trace.
- **Round 12, finding 3:** `may_be_taken` resolves the substitution, with the caller's `depth`.
- **`program_of`:** I found no place left in the `env` reading that compares a word with a program or a wrapper as written. `0` in `env_reads_more` is what `substituted_program` used. The per-unit cache gives no new verdict. Each call is charged by `has_command_substitution`, `substituted_program_at` and `base`. `folders_are_known` stops at the first backtick or `$` before it could compare such a word.
- **`older_gnu_differs` otherwise:** called for the text of every `-S` outside doubt, at every depth and in every reading. In the doubt branch `Kept` asks already, and `Unset` asks for a text that is not plain.
- **`$(` cost:** the scans are disjoint and stop after one without an end.
- **First reading:** the rework changes only the gate `env_reads_more`. Nothing is weaker than on `dev` in the code I traced.
- **Numbers:** `shell.rs` +99 and -31 matches the handoff. `mod.rs` and `deny.rs` did not change in this rework.
- **Not checked again:** the budget split, the queue, the older test change and the earlier design points, which this rework does not touch.
