# D-P019: under Full Access, an `env -S` whose command is a variable passes

**2026-12-26, decided by Pedro** (D-013), for issue [#109](https://github.com/PedroI1S/atrium/issues/109). It applies D-P003 to `env -S`.

**The case.** `env -S '${EDITOR} x.txt'` runs whatever `EDITOR` holds, and Atrium doesn't know the value. #109 reads the texts of `env -S` as `env` does, so it can tell such a line from others and could ask.

Pedro was asked whether these lines pass or ask under Full Access. He chose "Deixar passar" (let it pass), as recommended.

- **Rule:** when the command in an `env -S` text is a variable, and nothing else is in doubt, the line passes under Full Access, as on `dev`. The other presets ask, as before.
- **Why:** the shell's own form of it already passes (D-P003). With `X='sudo id'`, `$X`, `"$X"`, `env $X` and `env -S "$X"` are all Allow. Asking only for the `env -S` form would stop nobody and would cost ordinary lines: 459 of 3,321 generated ordinary `env -S` lines would have asked, nearly all for this reason.
- **What this accepts:** a value that starts with `-S` is an option for `env`, so `env -S '${X}'` can run a command that the shell's `$X` can't. `env "$X"` can do that already.
- **What still asks:** a variable that is only a part of the command's name (`s${U}do`), and a line that `env` may read in more than one way.
