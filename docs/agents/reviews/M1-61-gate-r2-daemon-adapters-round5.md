<!-- Reviewer: GPT-6.1 Sol via codex exec, read-only. Round 5 = agent/sonnet/M1-61-gate-r2-daemon-adapters 71327fa..b84efa3. 2026-12-09. -->

# M1-61 review, round 5 (Codex)

## Verdict

**request changes**

Round 4 findings 2–4 are fixed. Finding 1 is partially fixed: spaces and ordinary quoting now work, but the decoder still changes legitimate paths containing control characters. The focused tests pass; they do not cover this mismatch.

## Findings

### 1. Major — Double-quoted C escapes decode to the wrong path

- **Where / Problem / Fix:** [lifecycle.rs:833](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:833). The double-quote branch removes a backslash and copies the next byte. However, systemd’s [string-array printer](https://github.com/systemd/systemd/blob/v252/src/shared/bus-print-properties.c#L214-L247) calls `shell_maybe_quote(str, 0)`, whose [implementation](https://github.com/systemd/systemd/blob/v252/src/basic/escape.c#L441-L505) emits C escapes for control characters **inside double quotes**. For a path containing a tab, systemd prints `"/custom/a\tb"`; this decoder returns `/custom/atb`. Newlines and octal-escaped controls likewise become different paths, without increasing `skipped`. The broader accepted grammar therefore does not preserve every real systemd path. Decode systemd’s actual double-quoted escape format, preserving literal backslash sequences, and add regressions for tabs, newlines, octal controls, and literal `\t`.

## Round 4 findings

1. **Partially fixed:** ordinary quoting, repeated spaces, deduplication and overflow reporting work; control-character escapes still misplace paths.
2. **Fixed:** `WNOWAIT` preserves the leader until group signalling; normal completion and guard cleanup kill before reaping.
3. **Fixed:** fallible reader-thread creation occurs under the cleanup guard.
4. **Fixed:** PATH is supplied to a re-executed test subprocess through `Command::env`.

## Checked and fine

- Normal completion, timeout, excessive output, read failure and thread-creation failure all reach kill-before-reap cleanup.
- The leader can remain a zombie while stdout is awaited, bounded by the query deadline under normal scheduling. Final `wait()` has no separate deadline, so this is not a strict wall-clock guarantee during uninterruptible kernel waits.
- Reader-owned stdout and channel resources close when the reader exits. Same-group writers are killed; an escaped descendant retaining stdout remains the previously identified limitation.
- ETXTBSY retry is test-only, bounded, and retries only executable-busy errors. Persistent failure still fails the tests; command failures and cleanup assertions are not suppressed.
- Tests filtered by `unit_paths`, `a_lingering_descendant` and `lifecycle::unit_tests` passed with the prescribed toolchain and target directory.
- No files edited or commits made; worktree remains clean.