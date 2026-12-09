<!-- Reviewer: GPT-6.1 Sol via codex exec, read-only. Round 4 = agent/sonnet/M1-61-gate-r2-daemon-adapters ed29449..71327fa. 2026-12-09. -->

# M1-61 review, round 4 (Codex)

## Verdict

**request changes**

The manager query and executable selection address the main round 3 concerns, and the focused tests pass. However, parsing still loses legitimate manager paths, cleanup can signal a reused process group, and two additional error-handling and test-safety issues remain.

## Findings

### 1. Major — Parsing can leave real unit directories unprotected

- **Where / Problem / Fix:** [lifecycle.rs:731](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:731). Splitting whitespace and joining relative tokens is not a sound decoder. Systemd’s string-array printer uses `shell_maybe_quote`, including in [systemd v252](https://github.com/systemd/systemd/blob/v252/src/shared/bus-print-properties.c#L214-L247). A quoted path such as `"/home/my user/units"` never becomes the correct absolute path. Even under the claimed unquoted format, `/custom/a  b` loses its repeated space, and `/custom/a /b` loses the combined path. Speculative joined candidates also consume the 64-path limit: extra tokens can displace later genuine manager paths without increasing `skipped`. Defaults remain additive, but manager-only protection can disappear. Read the structured D-Bus string array, or implement the actual output grammar; handle limit overflow explicitly and add regressions for these cases.

### 2. Major — Final group kill occurs after releasing the PID

- **Where / Problem / Fix:** [lifecycle.rs:694](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:694) and [lifecycle.rs:711](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:711). Successful `try_wait()` reaps the child. If its group is empty, the identifier can then be reused before the unconditional `killpg`, potentially killing an unrelated same-user group. This is a race, not a demonstrated test failure. Preserve the unreaped leader until group cleanup is complete—for example, observe exit with `waitid(..., WNOWAIT)`, kill the group, then reap.

### 3. Minor — Reader-thread creation failure bypasses cleanup

- **Where / Problem / Fix:** [lifecycle.rs:647](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:647). `std::thread::spawn` panics if thread creation fails. The child has already started, and unwinding drops `Child` without killing or reaping it. The daemon catches the blocking-task failure and continues, potentially leaving a process or zombie behind. Use fallible `thread::Builder::spawn` and clean up on error, preferably with a cleanup guard.

### 4. Minor — PATH regression test uses unsound environment mutation

- **Where / Problem / Fix:** [lifecycle.rs:1369](/home/rodrigo/atrium-wt/M1-61-gate-r2-daemon-adapters/crates/atrium-host/src/lifecycle.rs:1369). Preserving existing PATH entries does not justify concurrent `set_var`: other test threads and library code may read the environment during either mutation. Run this regression in an isolated subprocess with PATH supplied through `Command::env`.

## Round 3 findings

1. **Partially fixed:** the command now queries the running manager, but its actual paths can be lost during parsing; finding 1.
2. **Fixed:** production selection uses only the two absolute candidates, checked for regular-file status, root ownership and write permissions.
3. **Partially fixed:** stdout and exit share a deadline, and the descendant regression passes; cleanup still has findings 2–3.

## Checked and fine

- Explicit timeout, read-error, excessive-output and missing-stdout branches kill the group before waiting for the child.
- The spawned child’s PID supplies its new process-group ID; there is no evident route to pgid 0 or 1. Identifier reuse is the separate issue above.
- No routine thread or stdout-fd leak was found: EOF or killing the group releases the reader. An escaped descendant retaining stdout would exceed that guarantee.
- `DBUS_SESSION_BUS_ADDRESS` and `XDG_RUNTIME_DIR` can redirect the inherited query environment. Under the stated threat model, controlling the daemon’s startup environment already controls its start; this is not an additional finding.
- Query failures log and retain defaults; added paths do not directly subtract existing protections.
- Tests matching `unit_paths`, `a_descendant_holding_stdout`, `systemctl` and `only_a_root_owned_executable_is_trusted` passed with the prescribed toolchain and target directory. The real-manager test skipped because no trusted `systemctl` was available.
- No files edited or commits made; worktree status remains clean.