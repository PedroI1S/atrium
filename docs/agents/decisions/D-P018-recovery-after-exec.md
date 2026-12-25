# D-P018: recovery may end a recorded process that has run another program since

**2026-12-25, decided by Pedro** (D-013), for the first point of issue [#69](https://github.com/PedroI1S/atrium/issues/69).

**The case.** After a crash, the daemon ends the processes that it recorded, and it recognises each one by its pid, group, start time and executable. A process that replaces itself with another program (`exec`) no longer matches. It goes on running, and what it could touch is blocked. On macOS that happens to every check and to every git process that starts Apple's `/usr/bin/git`.

Pedro was asked two things and took the recommendation on both:

1. **Recovery may end such a process,** when the number that the kernel gave to it proves that it is the recorded one. The kernel gives that number to one process only until the next boot, and `exec` keeps it.
2. **Linux before 6.9 stays as it is.** It has no such number, so the executable must still match there. The alternative was to accept pid, group, start time and boot, which rests on "practically impossible" and not on proof.

**What follows from the number:** a process with the same pid, group, start time and executable but another number or boot is no longer ended. It is another process.

The rule is in `docs/contracts/m1.md` §10 (rev 3.4), changed in issue [#117](https://github.com/PedroI1S/atrium/issues/117). The code follows in #69.
