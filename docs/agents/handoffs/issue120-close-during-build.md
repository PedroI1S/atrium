# issue120-close-during-build handoff: a terminal's close is verified also during a build (macOS)

Worker: Claude Opus 5.6 · Branch `agent/opus/issue120-close-during-build` (from `dev` @ `118c06a4`) · Status: **done on macOS 27.0.1, review round 1 fixed, ready for re-review. I didn't compile or run it on Linux** (no Linux target here; its code didn't change, but the unit tests are shared).

## Review round 1 (Neon, request changes)

All three findings are right. Fixed in `1899636b`; the proof is the same.

| Finding | Fix | Shown by |
|---|---|---|
| 1. The kernel is asked after time is up | `was_listed` and `session_of_group` check `until` before each question. `session_of_group` also no longer asks for the id of the exited process itself | New unit test `nothing_is_asked_after_time_ran_out`: time runs out in each question of a look in turn, and no other question may follow. I took out each of the nine checks in these two functions, one at a time: it fails each time |
| 2. `this_kernel_answers_as_its_source_says` can fail on correct code | The other session is `u32::MAX`, more than any pid. While a list isn't whole, another one is taken, for up to 60 s | Not provoked: neither a wrapped pid nor a cut-off list came up here |
| 3. Comments | "Two known limits", with the parent's `setpgid`; `close` names every load that can use up the time; `close` and `look_at_all` are shorter | |

Checked after that: `pty::` 24 tests and `m2s1_pty` 25 tests, three times each; `s10_close_is_verified_during_a_build` alone 15 of 15; clippy. The numbers below are from before this round and weren't measured again: the change adds a look at the clock before some questions.

## The idea

Before, a list of all processes was proof only if each of them had been found outside the session *before* the list was made. Each new process therefore cost another list, and during a build every list has new ones.

Now a process also counts if it **was never a member**. That stays true whenever it is found out, so it may be found out after the list, as long as the process that is looked at is the one that was listed. Nearly all processes of a build are of this kind. The issue's idea ("in another session and doesn't lead it") holds, but it needed two additions: "is it the listed one?", and a rule for zombies.

## The proof

`Verified` needs one whole list `L`, in which every process was outside the session `S` at the moment of `L`. Then `S` had no member at that moment, and a session without members gets no new one, except by the limits below.

Sources: XNU **12377.121.6** (macOS 26, the newest that is public), compared with **10002.61.3** (14.2, our minimum): the same steps in `kern_fork.c`, `kern_proc.c`, `kern_prot.c` and at the exit in `kern_exit.c`, and `proc_listpids` is identical. This Mac runs **13432.1.9 (macOS 27.0.1), whose source isn't public**. So what could be measured was measured there ("M"), with a scratch C program. The unit test `this_kernel_answers_as_its_source_says` keeps asking the running kernel for the main ones.

### Facts

| | Fact | Source |
|---|---|---|
| F1 | A list is one moment's: one loop under the process list's lock, over the living, then the exited | `proc_listpids`, `proc_info.c` |
| F2 | A new process gets pid, unique id, group and session in one step under that lock. Group and session are its parent's. Ids only count up, and none is given twice | `forkproc`, `kern_fork.c`; M |
| F3 | Only `setsid` leads to another session, and it makes the caller leader of a new one whose number is its own pid. `POSIX_SPAWN_SETSID` calls the same function in the new process. `login` and launchd have no other way. `setpgid` stays within a session | `setsid_internal`, `enterpgrp`, `kern_prot.c`, `kern_proc.c`, `kern_exec.c`; the callers of `enterpgrp` are only these two; M |
| F4 | A pid stays taken until its process is reaped, and longer while a group or session has that number | `forkproc`; M |
| F5 | The birth time is read after the pid is given and before anybody can see the process. It survives `exec` and exit | `forkproc`; M: 0 of 2000 outside the time of their own `fork` |
| F6 | `getsid` works for any user's process. It says `ESRCH` for one that has exited, is exiting, or isn't visible yet | `getsid`, `proc_find`; M |
| F7 | An exited process keeps its group until it is reaped, and the kernel still tells it. A group is in one session all its life | `proc_exit`, `reap_child_locked`, `pgrp_leave_locked`; M |
| F8 | A leader's children keep session and group after the leader is a zombie and after it is reaped | M |

### Every kind of process in a list

| Kind | What is concluded | Why |
|---|---|---|
| Alive in another session that it doesn't lead | Never a member | F2, F3: it is still in the session it started in |
| Leads another session | Outside *now*. Needs another list, after which it must still lead it | It may have been a member until a moment ago |
| In `S` | A member; no proof | |
| Older than the shell (smaller unique id) | Never a member, and it was in the list. Nothing else is asked | Members are the shell and its descendants, F2. Only if the shell's id is known, so not in a recovery after the shell has gone |
| Exited (zombie), and somebody alive in its group tells a session that is neither `S` nor its own pid | Never a member | F7 |
| Exited, nobody to ask, or it led its session | Another list. After that it is known: it starts nothing any more | |
| Exiting | `getsid` says `ESRCH`, then as exited; if it isn't told to be past its exit either, another list | F6 |
| Gone at the look | Another list | It may have left a child in `S` |
| The pid was reused between list and look | Another list: the new one was born after the list, or its birth isn't told | F4, F5. The clock is read just before the list is asked for, and `born < clock` is required |
| The pid is reused during a look | Another list: the id is read before and after all other answers | F2, F4 |
| Another user's | As above. Its birth is refused, so a new one needs another list; the old ones are older than the shell or known after one round | M: refused for 335 of 866 |
| Refused (id or session) | `Unverified`, as before | |
| launchd | Older than the shell, or leads session 1. If it is missing, the list isn't whole and proves nothing | as before |
| The kernel (0) | Left out, as before | `getsid(0)` would be about us |
| In the middle of `fork` | Not in the list: CR-35's limit | |
| In the middle of `exec` | Same pid, id, birth and session; only one of the two is listed | `proc_is_shadow`; M |

**Rejected:** "its parent was never a member", by the parent's id. After an `exec` the kernel fills in the *present* parent, so launchd for an orphan (M).

**Rosetta:** a program for Intel on Apple silicon gets another scale from `mach_absolute_time` than the birth times have (M: 3.4e14 against 8.2e12). Every process would have looked older than the list, which would have been a wrong proof. Such a process now takes 0 as the list's time, so births prove nothing there and new processes need another list as before.

### What it still can't see

1. CR-35's hidden `fork`, unchanged.
2. **A limit that `dev` has too and no text mentions: a `setsid` can be undone.** If a `setpgid` for the same process (by its parent or another thread), or its own `exec` in another thread, began before the `setsid` and ends after it, the process is back in its *old* session. M: 810 of 20000 with a racing `setpgid`; with an `exec`, nearly each time in a program made for it. `dev` remembered a leader for good, so it would have missed such a member from then on. Now a leader is looked at again after every list, so it is only missed if that call outlasts every look, like CR-35's `fork`.

**For the orchestrator:** the second limit belongs next to the first in S10 of `m2-stage1.md` and in the text in Settings. I may not change the contract.

## What changed (`pty.rs`)

- `Seen`: `Never`, `Outside` (leads another session now), `Exited`, `Vanished`, `Refused`, `Member`.
- `look_at_all`: the rules above. New processes are looked at first and those that have exited before the others, so that few are gone. Once a list can't be proof any more, the known ones are skipped and the next list comes at once (not in the first round, which must find the members).
- `trait Kernel` with the single questions, and `System`, which turns them into `Processes`. So the tests can let something happen between any two system calls.
- The shell's unique id is kept in `Session`.
- `macos_clock`: the list's time, or 0 under Rosetta (`4c1eea9e`).
- No signature, timeout, signal or Linux code changed. Module, `close`, `look_at_all`, `look_at_process`: comments.

## Numbers

Debug builds, about 900 processes, 10 cores, nothing else building, before and after run right after each other. "After" is the code of `4c1eea9e`, "before" is `dev`'s. The load is 8 threads that start processes without a pause. Each close has a shell and a job that ignore `SIGHUP`, with 20 ms grace unless noted. A run stops after 50 s, so slow ones have fewer closes.

| Load (started a second) | Before: closes, **unverified**, median / p95 / max ms | After |
|---|---|---|
| `true` (3600 / 3500) | 82, **13**, 282 / 2020 / 2022 | 100, **0**, 40 / 125 / 193 |
| `true` in a group of its own (3600 / 3700) | 33, **18**, 2020 / 2021 / 2021 | 100, **0**, 47 / 112 / 158 |
| `sh` with a pipeline (750 / 700) | 100, 0, 53 / 448 / 914 | 100, 0, 29 / 60 / 79 |
| `sh` leaving orphans (1100 / 1100) | 100, **1**, 48 / 938 / 2030 | 100, **0**, 31 / 108 / 143 |
| each calls `setsid` (2100 / 2000) | 85, **6**, 358 / 2021 / 2022 | 100, **0**, 34 / 48 / 54 |
| nothing, 20 ms grace | 100, 0, 27.1 / 27.3 / 28.5<br>100, 0, 27.3 / 28.2 / 29.6 | 100, 0, 27.2 / 27.4 / 28.0<br>100, 0, 27.0 / 27.7 / 28.4 |
| nothing, no grace | 200, 0, 4.9 / 5.0 / 5.4<br>200, 0, 5.9 / 7.5 / 7.6 | 200, 0, 4.8 / 4.9 / 5.6<br>200, 0, 4.9 / 5.8 / 6.2 |

- **Idle closes aren't slower.**
- **Never `Verified` with a member left** (by `getsid`, right after each close), before or after.
- **`s10_close_is_verified_during_a_build` alone:** before, 8 of 15 runs failed; after, 0 of 15 (and 0 of 25 earlier).
- Earlier runs while other builds were going showed less difference, because the load threads themselves got less done. At 700 to 1250 `true` a second `dev` was verified in all of 280 closes too. While I was still working on the new code, one kind of run had unverified closes: 17 of 42 with `setsid` and a line printed for each process looked at, which slows each round. The same code without the printing had none. The slowest close I saw without printing took 1287 ms (`setsid`, load average near 48, before the last change to the order).

**How likely another round is.** Counted with temporary printing, 8 threads of `true`: a round that sees no member takes 1.4 ms (release 0.8), and 60 of 301 were proof (release 60 of 165). In the worst mix it was 60 of 398 (own groups; `setsid` in release: 60 of 495). The reason is nearly always a process that was gone before it was looked at. The longest run of failures was 32 rounds. 2 s have room for many hundreds; at 12% each, even 300 failures in a row have a chance of about 2e-17. That treats rounds as independent, which they needn't be, and it isn't a guarantee: a machine so loaded that the daemon hardly runs can still use up the time.

**Not covered by the new rule:** a load in which every process calls `setsid`. Such a process still needs another list. It was verified each time here, because the next list now comes so soon.

## Tests, and the change that makes each fail

I made each change by hand, ran the tests, and undid it. All in `pty.rs`. That was before `4c1eea9e` and before review round 1, which left these rules as they are (`was_listed` and `session_of_group` are written a little differently since).

| Change to the code | Fails |
|---|---|
| `Never`: don't ask `was_listed` (a reused pid counts as listed) | `a_member_that_hides_its_child_is_found_out`, `persistent_outside_cache_…`, both `…_lineage_…` tests |
| `Outside`: leave out `all_known &= was_known(id)` (left with `setsid`; leader seen only after the list) | the same without `persistent_…`, `a_leader_is_looked_at_after_each_list`, `others_starting_…`, `a_look_at_all_ends_…` |
| `Exited`: leave out `all_known = false` (exited after starting a child) | `a_member_that_hides_…`, `a_leader_…`, `others_starting_…`, both lineage tests |
| `Exited`: `all_known &= was_known(id)` instead (a former leader that has exited) | `a_leader_is_looked_at_after_each_list` |
| `Vanished`: leave out `all_known = false` | `a_member_that_hides_…`, `a_look_without_proof_…`, `others_starting_…`, both lineage tests |
| `Outside`: `for_good = true` (a leader that came back) | `a_leader_is_looked_at_after_each_list`, `others_starting_…` |
| `look_at_process`: leave out `session == pid => Outside` | `who_was_never_a_member`, both lineage tests |
| … `session != pid` for an exited one | `who_was_never_a_member` |
| … an exited one with nobody to ask is `Never` | `who_was_never_a_member`, both lineage tests |
| … `same = true` (id not read again) | `who_was_never_a_member` |
| … `id <= leader` | `who_was_never_a_member` |
| `session_of_group`: without `has_left`; without the other one's id; `still_there = true` (three changes) | `who_was_never_a_member`, each |
| `was_listed`: without `born < self.listed` | `a_later_process_with_a_listed_pid_isnt_the_listed_one`, both lineage tests |
| … without the second id | `a_later_process_…` |
| `Never`: `all_known &= was_known(id)` (the old rule) | `others_starting_and_exiting_dont_prevent_the_proof` |
| … and the known ones are never skipped (`round > 100`) | also `a_build_doesnt_prevent_the_proof` |
| `else if members.len() > 1` instead of `!members.is_empty()` | `s10_a_living_member_is_never_missed_during_a_build` (in `m2s1_pty.rs`) |

- `a_lineage_that_hides_or_leaves_is_never_taken_for_empty` tries every way to place 4 events (birth, `setsid`, exit, reaping, a new group, a build's processes, with the lowest free pid reused at once) before any single system call of a look, with a `fork` already under way: 275,000 looks. The old one had 8 events, but only between whole looks at a process. `a_long_lineage_…` tries 30,000 fixed random courses with up to 200 events.
- `s10_a_living_member_is_never_missed_during_a_build` (new): during the same 8 threads, once a member that stays and once a chain of processes that start the next one and exit. For 2 s each, every look must notice them. 10 of 10 runs passed. It wouldn't show every mistake: without the `Vanished` rule it still passed 3 of 3 times, because the moment is too short to hit. The unit tests show that one.
- `s10_close_is_verified_during_a_build` is unchanged.

## To verify

These work in fish. Each takes less than a minute after the build.

```
env CARGO_TARGET_DIR=/Users/pedro/.t-120 cargo clippy --locked -j 4 -p atrium-host --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-120 cargo test --locked -j 4 -p atrium-host --lib pty::
env CARGO_TARGET_DIR=/Users/pedro/.t-120 cargo test --locked -j 4 -p atrium-host --test m2s1_pty
env CARGO_TARGET_DIR=/Users/pedro/.t-120 cargo test --locked -j 4 -p atrium-host --test m2s1_pty s10_close_is_verified_during_a_build
```

## Unsure, or not checked

- **Linux:** I didn't compile it; Neon's review says the code before round 1's fixes compiles there without warnings. CI has to show that nothing is unused there and that the shared tests pass.
- **Only macOS 27.0.1 on Apple silicon ran it.** 14.2 and 26 were only read, an Intel Mac not at all. In 14.2's source I compared the places that the facts name, not whole files. The versions between it and 26 weren't read.
- **Rosetta:** the two scales were measured with a C program. Atrium itself wasn't built for Intel, so the guard (`macos_clock`, `is_translated`) has run only in a native process, where it says "not translated". No test fails if it is taken out.
- `s10_…during_a_build` can in principle still fail on a very overloaded machine, since time decides.
- The measuring programs were scratch and are deleted.
