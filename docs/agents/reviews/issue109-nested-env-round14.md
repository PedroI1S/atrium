# issue109-nested-env review, round 14 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**request changes**

Round 13's lines are closed by trace. `shell_run` misreads one thing the shell does, `$$`, and a blocked command then gets an Allow. A second, smaller finding is about cost. I ran nothing: every result below comes from reading the code and from what I know of the shell and of `env`.

## Findings

### 1. `$$` is not taken as one thing, so the `(` or `{` behind it starts a run that the shell doesn't have

- **Where:** `crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs:3752` (`shell_run`, `$(`), `shell.rs:3902` (the `${` arm of `split_text_at`), `shell.rs:3783-3796` (`misleads`).
- **Cases, all in `"…"`.** The shell puts its process number for `$$`, and the `(` or `{` behind it is plain text that `env` splits.
  - a. `env -S "-u $$( -S 'sudo id' )"`. `env` gets `-u 123( -S 'sudo id' )` and runs `sudo id )`. **Allow.**
  - b. `env -S "-u $${ -S sudo\\_id }"`. `env` gets `-u 123{ -S sudo\_id }` and runs `sudo id }`. **Allow.**
  - c. `env -S "-u $(echo N$${) sudo id })"`. The shell's `$(…)` ends at the first `)` and prints `N123{`, so `env` runs `sudo id })`. **Allow.**
- **Trace:**
  - a. The line's lexer pushes the first `$` and reads `$(…)` at the second. No `$` is plain, so `Runs::All`. `shell_run` does the same: it returns a run at the second `$`, with a sure end. The whole text is `-u` and one word, so no command is left.
  - b. `name` is everything up to the `}`. With `All` only a `'` in it is unclear (`shell.rs:3915`). `-u` takes `$` and the marked word. The `Unset` reading leaves `-u $`.
  - c. `scan_paren` reads `${) sudo id }` as a `${…}` and ends at the last `)`. `misleads` finds nothing, so the run is sure and `-u` takes all of it.
  - `dev`'s own reading denies none of the three: the text in the inner `-S` keeps its quotes or `\_` in a and b, and in c the command there is `N$${)`.
- Not weaker than `dev`. It is the nested form that this task is to deny, and nothing asks.
- **Fix:** in `shell_run`, when the shell runs the text (`All`, `Unclear`), return `$$` as a run of its own (two characters), so that the second `$` starts nothing. Inside a run, `scan_paren` is also the line's lexer's and should stay as it is for `dev`'s reading: let `misleads` answer true for `$$(` and `$${`. Add the three lines to `a_substitution_in_a_text_ends_where_the_shell_ends_it`, with `ASK` or `PRIV` as they come out.

### 2. With `Runs::None`, a `$(` without an end is scanned again from every later `$(`

- **Where:** `shell.rs:3732-3738`.
- **Case:** `env -S '$($($($( …'` with `n` times `$(`. `scan_paren` runs to the end of the text, `closed` is false, the function returns `None`, and the next `$(` scans to the end again. That is about `n²` units for a text of `2n` characters. A few KB can use up the second reading's budget, and then the line asks.
- The code before round 13 had `no_end` for this. The handoff still says "splitting is linear" (line 498 by `grep`).
- It is charged, so it cannot loop or give an Allow by itself.
- **Fix:** remember in `split_text_at` that a `$(` had no end, as `no_close` does for `${`, and look for none again. Add a line of many open `$(` in `'…'` to `i109_the_cost_grows_with_the_line`.

## Already on dev

- A `\` and a newline between `$` and `(` in `"…"`: the shell joins the two and runs the substitution, but the lexer takes it for plain text, so `echo "$\⏎(sudo id)"` is not read as running `sudo id` (⏎ is a newline). It also makes `Runs::None` for a command in which the shell runs something. I found no new effect of that in the `env` reading, since `None` reads `$(` with `scan_paren` too.
- `env --unset sudo id` and `env --unset sudo env -S 'echo hi'` (issue 134), `bash -c '"c"url …' | sh`, and `scan_backtick` dropping every `\`: settled.

## Checked and fine

- **Round 13, findings 1 and 2:** the review's lines and the neighbours in the new test end where the shell ends them, by trace.
- **Round 13, finding 3:** `older_gnu_differs` keeps a trailing blank behind a last word that starts with `-`. `timeout -s⏎` and `nice -n⏎` are such words too. I found no other last word that takes its value from the text's end and then runs what follows.
- **Round 13, finding 4:** the comment and row 13 now agree with the code.
- **`Runs`:** `plain` and `ran` start false in each new `Builder`. Inner lines, `find -exec` and `<(…)` are `Unclear`. Apart from the `\`-newline case above I found no `None` where the shell runs something.
- **`shell_run` indexes:** a last `$(`, `${`, `$[` or backtick gives no out-of-range read.
- **`Unclear`, up to the last backtick:** it asks whenever a blank, quote, `\` or `$` is inside. It can turn a Deny into an Ask in an inner line, which row 14 and the handoff say.
- **`${X:-…}` with a default that is a text** (`env -S "${X:--S sudo\\_id}"`): it needs the shell's own unknown value (D-P003). By reading, no finding.
- **`split_text_at` on `chars`:** the marks and the index behind `VAR_END` are right.
- **Paths:** `git diff --name-only origin/dev...HEAD` shows the brief's owned paths, the brief, D-P019 and the reviews.
- **Not checked again:** the budget split, the queue, the older test change and the earlier design points, which this rework does not touch. I did not re-measure the handoff's counts.
