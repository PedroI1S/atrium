# D-P007: copying or reading all of home still asks under Full Access

**2026-12-14, decided by Pedro** under D-013, after Neon's second review of M2S1-06 (finding 2). It is the one exception to D-P003 and D-P005.

**The case.** `tar -cf out.tar ~`, `zip -r`, `cp -r`, `rsync -a`, `diff -r`, `git diff --no-index` and `git grep` read a whole tree, hidden files included. When the tree is home, a folder that holds home or `~/.config`, Atrium reads the command in full and knows the credentials and its own data are in there. M1 marks that root Unread, which asked in every setting. D-P003 would have let it run under Full Access, although it is neither a call Atrium can't read nor a gap in what it protects.

Pedro was shown both outcomes and chose "Continuar pedindo" (keep asking).

- **Rule:** a whole-tree reader whose root is home, an ancestor of home or `~/.config` is a non-rememberable Ask in every setting, FullAccess included. A hard-deny hit still wins.
- **Own reason in the engine:** `UnreadReason::WholeTreeOfHome`, so no other Unread part gets the floor by accident.
- **Also asks:** a call that names home as the destination of such a tool (`rsync -a x/ ~`, `tar -xf a.tar -C ~`). The tool table doesn't tell the two roles apart, and M1 asks there too.
- **Not covered:** searches and listings of home (`grep -r`, `find`, `ls -R`, `du`), which S8 exempts, and a line Atrium can't read in full (`tar -cf out.tar $HOME`, a `for` loop), which runs under D-P003. rev 4 §0 says why no parser can close that.

**Recorded with it, with no new decision** (the same review, finding 1): rev 4 §2 already says that padding a line must not buy an Allow. The engine reads the possible values of attached options (`-f<path>`) on a small budget of their own. When the line's words use up that budget, or its filesystem caps, the call is **Exhausted**, which asks in every setting, and no longer Unread. An ordinary compiler line has to fit in that budget, so it is twice what M1 gave it.
