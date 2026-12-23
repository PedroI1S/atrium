# M2S1-04-pty review, round 8

**Reviewer:** Claude Opus 5.5 (cross-provider), read-only
**Scope:** `41d62e41..96fccb00` (commit `96fccb00`, test fixtures and handoff only), checked at merge HEAD `74042bdc`. The merge brings in nothing under `crates/atrium-host`, `docs/contracts` or the M2S1-04 handoff.

## Verdict: **request changes**

Two findings, both Low. The fix does what it was meant to do: each test builds a real stopped job and a real HUP-ignoring job in the terminal's session, every wait has a time limit, and the suite passes reliably on Linux. But moving to `/bin/bash -i` costs the close test some of what it proved, and part of the handoff's new text is not accurate.

## Findings

### F1 (Low): with bash, the close test no longer shows that `Pty::close` reaches the background jobs and the pipeline

When interactive bash gets SIGHUP, it first sends SIGHUP to every job, plus SIGCONT to stopped ones, and then dies. `Pty::close` sends SIGHUP first, so in `s10_close_kills_jobs_and_pipeline` bash kills `sleep 600 &`, the stopped job and the 3-process background pipeline itself. The only job whose death depends on `Pty::close` is the single-process HUP-ignoring one. Dash (Ubuntu CI's `/bin/sh` in the old fixture) does not resend SIGHUP, so there `Pty::close` had to reach every job group itself.

**Concrete failure.** A mutant in which `signal_member` returns early for any process that is not its group's leader (`getpgid(pid) != pid`):
- with the new fixture, `s10_close_kills_jobs_and_pipeline` **passes**;
- with `run_interactive("disown -h -a")` added after `start_background_jobs` (bash's resending off, like dash), the same mutant **fails** the close test: `close did not verify …; live=[…]`, the two non-leader `sleep`s of the background pipeline;
- the unmutated code passes with `disown -h -a`.

**Contract sentence:** S10 Test, "foreground, background and stopped jobs, and a pipeline, all killed on close".

**Why only Low:** `s10_natural_exit_kills_remaining_jobs` still catches this mutant, because bash sends no SIGHUP to running jobs on `exit`. On macOS the old fixture was already bash 3.2 acting as `/bin/sh`.

**Possible fixes:** run `disown -h -a` before closing in the close test; or make the HUP-ignoring job a group of several processes, for example `/bin/sh -c 'trap "" HUP; echo IGNO""RES:$$; sleep 600 | sleep 600'` (the member counts change).

### F2 (Low): parts of the handoff's Round 12 text are not accurate

`docs/agents/handoffs/M2S1-04-pty.md`, Round 12:
- **HUP trap listed as a root cause.** "Root cause: … and the HUP-ignoring job relied on interactive shell `trap '' HUP` inheritance" cannot be part of the failure in run 49699490463: both tests failed in `wait_until_stopped`, and the old fixture called that before it typed `trap '' HUP`.
- **Unproven root cause stated as fact.** "raced `exec`/readline on macOS" is a hypothesis nobody could test on macOS. The commit changes three things at once (bash instead of `sh`, waiting for each prompt, a job that stops itself), so a green macOS CI run won't show which one fixed it. Write it as a hypothesis.
- **"Kept" should be "added".** In `s10_natural_exit_kills_remaining_jobs`, the strict stopped/ignoring membership checks are new in `96fccb00`.

## Answers to the review questions

- **The stopped job** is still the kind S10 is about: its own process group in the terminal's session, listed as a job (bash's "There are stopped jobs" warning confirms it), stopped by itself before `exec`. Both tests check that it is a session member and stopped.
- **The HUP-ignoring job** is still the kind S10 is about: the ignore setting survives `exec`, the pid is printed only after the trap is set, and the natural-exit test checks that it outlives the shell.
- **Predates this change (not a finding):** a mutant that skips stopped processes in `signal_member` passes both S10 tests, with the new fixture and the old one; something else always kills the stopped job (bash's SIGHUP/SIGCONT on close; SIGTERM/SIGCONT, or the kernel's orphaned-group SIGHUP/SIGCONT, on exit). `s10_close_hangs_up_before_killing` catches it.
- **`/bin/bash`:** hides what F1 describes. It exists on Ubuntu runners and macOS; if missing, `Pty::spawn` fails and the test panics. Bash 3.2 accepting `--noprofile --norc +H -i` was checked from source, not run.
- **Hangs:** every wait has a limit (`read_until_prompt` 20 s, `wait_until_stopped`, the natural-exit loop, `close`); EOF or a read error panics; dropping the `Pty` kills the session. Exact member counts, at least 6 groups, and the HUP-ignoring job outliving the shell mean a missing job fails the test. The longest typed line is 73 columns.
- **Rest of the handoff:** accurate apart from F2 (counts 9 and 7 members, at least 6 groups, test counts). "Uncommitted for independent Codex Sol review" is out of date, as in earlier rounds.

## What I ran

Toolchain 1.99.1, 6 jobs:
- `cargo fmt --all -- --check`, `cargo clippy --offline --locked -p atrium-host --all-targets -- -D warnings`: passed.
- `cargo test --offline -p atrium-host`: **157 passed, 0 failed, 8 ignored** (lib 81, adversarial_supervise 9, lifecycle 5, m2s1_pty 25, m2s1_supervise 3, peer 3, supervise 31).
- The two S10 tests 20 times: 20/20. The `m2s1_pty` suite 25 times, 5 at a time: 25/25.

| Mutant | Close test | Natural-exit test |
|---|---|---|
| Skip stopped processes (`signal_member`) | passes | passes (`s10_close_hangs_up_before_killing` fails) |
| Same, with the old test file (bash as `/bin/sh` here) | passes | passes |
| No kill phase | fails | fails |
| Signal only the shell's own group | fails | fails |
| Signal only group leaders | **passes** | fails |
| Same, with `disown -h -a` added | **fails** | — |

## What I only read
macOS behaviour (bash 3.2 options, `ps` showing `T` for a stopped process): macOS CI has to confirm it. The CI run's details (no GitHub access). The brief, contract S10 and S13, round 7's review, and `Pty::close`, `hang_up`, `wait_until_empty` and `signal_member`.

Cleanup: mutant `sleep 600` processes killed, scratch copies deleted, worktree clean.
