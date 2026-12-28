# issue109-nested-env review, round 15 (Claude Sonnet)

Reviewed by a fresh, read-only Claude Sonnet subagent, because Gemini's quota is used up: the exception to the pairing rule in D-P016.

## Verdict

**request changes**

Round 14's two findings are closed, by trace. One zsh modifier that round 14's new rule should catch is missed, and one row of the handoff is not accurate. I ran nothing: each result comes from reading the code and from what I know of zsh, bash and `env`.

## Findings

### 1. `zsh_goes_on` misses the `f` modifier (and reads `F:n:` and `W:sep:` one `:` too far), so a modifier with a blank is split and gets an Allow

- **Where:** `crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs:3840` (`zsh_goes_on`), at lines 3847 and 3851.
- **Case:** `env -S "-u $?:fs/z/N x/ sudo id"`. In zsh, `f` repeats the modifier that follows it (`:fs/l/r/`). `$?` is `0` and has no `z`, so `env` gets `-u 0 sudo id` and runs `sudo id`.
- **Trace:**
  - The lexer calls `note_dollar` at the `$`. `parameter` ends behind `?`. `zsh_goes_on` sees `:`, then `f` and `s`. `f` is not `g` or `w`, so it takes the alphanumeric arm, steps to `s`, and loops. At the top `s` is neither `[` nor `:`, so it returns false. Nothing is noted, and `Runs` is `All`.
  - `split_text_at` calls `shell_run`, which gets the same false. The words are `-u`, `$?:fs/z/N`, `x/`, `sudo`, `id`, and nothing is unclear.
  - `-u` takes `$?:fs/z/N`, the command is `x/`, and the line is **Allow**.
- The same line with `:s` asks (the test has `$$:s/1/N x/`). `:gfs` and `$X[1]:fs/…` are missed in the same way.
- **The same function, `F` and `W`:** they take two delimiters (`F:expr:`, `W:sep:`), and the next modifier follows with no `:`. The code counts `left = 3`. With `env -S "-u $?:F:2:h:s/z/N x/ sudo id"` the third `:` is the one before `s`. Then `i` is at `s`, the top of the loop returns false, and the line is Allow too.
- It is Allow on `dev` and in round 13 as well, so nothing gets weaker. It is the kind that round 14 set out to mend (row 16).
- **Fix:** skip `f` with `g` and `w`. For `F` and `W`, take two delimiters and then go on with the flags and the modifier, without expecting a `:` (`s` there must take its three). Add `$X:fs/a/b c/`, `$X:gfs/a/b c/` and `$X:F:2:h:s/a/b c/` to `i109_what_the_shell_runs_is_no_text_of_env`, and the first line above to `a_parameter_in_a_text_ends_where_the_shell_ends_it` with `ASK`.

### 2. Handoff row 16 says "a blank or quote", but the code asks for more

- **Where:** `docs/agents/handoffs/issue109-nested-env.md:89`, against `shell.rs:3867-3870`.
- **Case:** `env -S "node x $IMG:stable$TAG"` has no blank or quote behind `$IMG`. `zsh_goes_on` takes `t` for the delimiter of `:s`, finds no second `t`, meets `$`, and returns true, so the line asks. A `(`, `{`, `[` or backtick behind it does the same. In part (b), `$X[` with a `(`, `{`, `[` or backtick inside also asks, with no blank.
- This is a list for Pedro of lines that newly ask, so it should name them all.
- **Fix:** in row 16, (a) and (b), add "or a later `(`, `{`, `[`, backtick or (in (a)) `$`", with one example such as `env -S "A=$IMG:stable$TAG node x"`.

## Already on dev

- Nothing new beyond what the handoff and issue 134 record.

## Lines to run

- `env -S "-u $?:fs/z/N x/ sudo id"` and `env -S "-u $?:F:2:h:s/z/N x/ sudo id"`: finding 1's zsh side, with a function in place of `env`.
- `env -S "-u $?:S/z/N x/ sudo id"`: I am not sure whether this zsh has an `S` modifier that takes `/l/r/`. If it does, it is missed in the same way.

## Checked and fine

- **Round 14, finding 1:** the three lines of the review and their neighbours (`$$$(`, `$$$$(`, a `$$` inside a `$(…)`, a literal `$` in front) pair from the left and ask or deny. A `sure` end with `$$` has no `(`, `{` or zsh part behind it.
- **Round 14, finding 2:** `no_end` is used only with `Runs::None`. There `env` splits by its own rules whatever the shell would call a run, so a later closed `$(` that is now split is read as `env` reads it.
- **`parameter`:** it ends for `$_ $- $! $@ $* $10 $# $#X $=X $~X $^X $+X`, and I found no index out of range. A non-ASCII name (`$é[ 1 ]`) is not taken as a parameter. It needs a value that only the shell's `$X` rule covers (D-P003).
- **`zsh_goes_on` cost:** each scan stops at the next `$`, `[` or end, or finds its delimiters, so it stays linear, though it is not charged.
- **`\$$(cmd) sudo id`:** Deny in round 13, Ask now. This is among the 188 that the handoff counts.
- **`note_dollar`, `starts_no_run`:** I found no `plain` or `ran` lost that round 13 had right in a way that changes a verdict.
- **`misleads`:** the `$$` rule only adds asks.
- **Paths and size:** only owned paths, the brief, D-P019 and the reviews changed. `shell.rs` is 125 new and 20 gone, as the handoff says.
- **Not re-measured:** the handoff's counts and test numbers. Points 1 to 9 were checked only where this rework touches them.
