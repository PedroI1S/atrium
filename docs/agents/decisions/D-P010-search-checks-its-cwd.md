# D-P010: a recursive search always has its cwd checked for hard denies

**2026-12-15, decided by Pedro** under D-013, after Neon's sixth review of M2S1-06. It makes a check stricter; it loosens nothing.

**The case.** `rg`, `grep -r` and `git grep` read the cwd when they name no tree. Atrium decides which words name a tree, and when it took a word that isn't one for a tree (a pattern, an option's value, an option it doesn't know), it checked that word and not the cwd. Run in `~/.ssh` or above Atrium's data, such a search read them unchecked, and since D-P003 a line Atrium can't read in full runs under Full Access. Reviews 4 to 6 each found more words of this kind (`rg -f`, git's folder options, `--output` look-alikes, unknown options). Most were already on `dev`.

Pedro was shown the trade and chose "Yes, always check it": end the class instead of fixing each word.

- **Rule:** a recursive search that names a tree also has its cwd checked for hard denies. A hard-deny hit there blocks the call, in every setting; nothing else found in the cwd counts (not its Unread parts, not D-P007's whole-home ask, not Home's read-only rule), so a search run in an ordinary folder, or in home, is decided as before. With a word Atrium couldn't place, the cwd is checked in full, as review 6 made it.
- **Accepted cost:** a false block when the cwd is protected and the tree named is elsewhere: `rg foo ~/proj` run from inside `~/.ssh` or `~/.local` is HardDeny, though it reads neither.
- **Not covered:** tree readers that don't read the cwd by default (`tar`, `zip`, `cp -r`, `rsync`, `diff -r`, `git diff --no-index`), and D-P007's ask for a whole-tree read of home, which still depends on the words being read right.
- **In the engine:** `ToolEffects::searches_cwd`, set in `classify_search` and `git_grep`; the check is in `resolve_command_targets`. It spends filesystem caps of its own and runs once per cwd in a call, so a big cwd never makes a search Exhausted; when its caps run out, nothing is found (review round 7, finding 3).
