# M2S1-02-git review, round 6

Codex Sol 6.1, independent review of f2d83dbd, 2026-12-15.

**REQUEST CHANGES — 1 Major finding.** Reviewed HEAD `f2d83dbd2a0bcc40335d7d0118b2c5696fa8318b` against `origin/dev` `c7fc3f9dcb7353ec548e50db6ac84f519a709fe8`.

**Major — readable files can still disappear from mixed-filter diffs.** At `crates/atrium-git/src/runner.rs:435`, stderr undergoes lossy UTF-8 decoding; `crates/atrium-git/src/snapshot.rs:410` then uses that diagnostic to remove a path from retries. Independently reproduced with failing raw filename `bad\xff.dat` and readable UTF-8 filename `bad�.dat`: the former’s diagnostic matches the latter. Atrium reports the readable file as **+0 −0, zero hunks, `truncated: false`**; ordinary Git stages it successfully as **+1 −0**. **Fix:** preserve diagnostic bytes for matching, or fall back to bisection whenever decoding may be lossy. Add summary and hunk regressions. [Reproducer](/tmp/atrium-gate-probes.rs).

The round-5 attribution finding and original relative-PATH case are fixed. Executed coverage confirms replacement preservation with reflogs on/off, success beneath hook commits, relative/empty PATH entries, `GIT_EXEC_PATH`, shell expansion, missing filters and explicit retry-budget exhaustion. Independent interrupted-amendment probes also preserved the exact index. Remaining source inspection found no additional findings.

**Verification:** Linux, Git 2.56.1, Rust 1.99.1, four jobs, worktree target: **225 tests passed**, formatting and locked/offline clippy passed. Independent probes: **2 passed, 1 failed** as reported above. CI, macOS and Git 2.39.5 were not run by this reviewer; shared host issue **#4/#35** is excluded. No tracked edits, repository Git writes or PR actions.
Orchestrator verification. The crate suite passed 225 tests with Git 2.39.5 before adding the new regression.
