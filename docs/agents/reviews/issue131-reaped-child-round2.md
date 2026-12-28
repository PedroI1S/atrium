# issue131-reaped-child review, round 2 (Neon)

## Verdict
**approve**

## Findings
None.

## Already on dev
- **macOS `proc_refdrain` window** ([m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L614-L651), handoff Gotcha #3 at [issue131-reaped-child.md](../../../docs/agents/handoffs/issue131-reaped-child.md#L20)): unchanged from round 1 and already present on `dev`.

## Checked and fine
- **Round 1 Finding 1 (`hidepid=1` on Linux)** — [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L583-L612): Fixed cleanly. On `ErrorKind::PermissionDenied` from `/proc/{pid}/stat`, `process_state` compares the UID of `/proc/{pid}` against `/proc/self` via `std::os::unix::fs::MetadataExt::uid` (no `unsafe`), returns `None` when `theirs != ours`, retries `process_state(pid)` if `/proc/{pid}` vanished (`NotFound`/`ESRCH`) between the two calls, and panics loudly on same-UID denial or any other metadata error. Brief points 1 and 3 remain intact; the doc comment and handoff Gotcha #4 ([issue131-reaped-child.md](../../../docs/agents/handoffs/issue131-reaped-child.md#L21)) accurately describe the behavior (including `dev`'s behavior for both `Recorder::clear` and `dropped_runtime_...`).
- **Can any test in `m2s1_checks.rs` reach the `hidepid=1` setuid/effective-user limit?** No. Every check in [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs) runs `/bin/sh` with shell builtins and standard non-setuid utilities (`true`, `sleep`, `touch`, `printf`, `cat`, `head`, `test`, `setsid`, `timeout`, `kill`); `a_child_is_unreaped_until_it_is_waited_for` runs `/bin/cat`, and `env_isolated` re-execs the test binary itself. No test starts a setuid/setgid binary or otherwise changes its child's effective user or dumpability.
- **Round 1 Finding 2 (non-UTF-8 `comm` on Linux)** — [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs#L591-L599): Fixed cleanly. Reads `/proc/{pid}/stat` as raw bytes via `std::fs::read`, locates the last `b')'` with `stat.iter().rposition(|&b| b == b')').unwrap()`, decodes UTF-8 only on `&stat[name_end + 1..]`, trims leading whitespace, and takes field 3 (`fields.as_bytes()[0]`) and field 22 (`fields.split_whitespace().nth(19)`), matching [supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1293-L1334) and [supervise.rs](../../../crates/atrium-host/src/supervise.rs#L1882-L1886).
- **Linux compilation, clippy, and scope:** All types, closures, UFCS `MetadataExt::uid`, `libc::ESRCH`, and `#[cfg]` gates check cleanly for Linux with no clippy lints triggered; `git diff c7ab6f88 HEAD` touches only [m2s1_checks.rs](../../../crates/atrium-checks/tests/m2s1_checks.rs) and [issue131-reaped-child.md](../../../docs/agents/handoffs/issue131-reaped-child.md), and all worker commits remain strictly within the brief's owned paths with no product changes. Everything else verified in round 1 (macOS `ps`/`date`, `a_child_is_unreaped_until_it_is_waited_for`, `Shell` guard in [m2s1_pty.rs](../../../crates/atrium-host/tests/m2s1_pty.rs#L1192-L1244)) is untouched.
