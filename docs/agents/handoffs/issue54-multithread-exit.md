# Issue #54 · Linux child identity

Confirmed before changing behaviour. A trace showed `/proc/<pid>/exe` returning `ENOENT` with unchanged PGID and start time. The second stat still showed a zombie leader with `PF_EXITING` and two threads. `judge_exe_read` returned `Unverifiable`, so spawn failed before the zombie fallback.

Only the just-spawned child path now waits up to 50 ms for this race using `waitid(WNOWAIT)`. It requires matching kernel timings and a reported exit code or signal after the final read. A live worker, `ECHILD` or changed identity cannot authorize the fallback. Ordinary identification, recovery, macOS and existing tests retain their behaviour.

The Linux regression runs the test binary with two sleeping workers and varies PATH lookup time to overlap exit. Three focused runs of 1,024 spawns each failed 79, 111 and 76 times before the fix (266/3,072, 8.66%) and 0, 0 and 0 times after (0/3,072, 0%). Two pure decision tests cover the ambiguous leader and rejection cases.

Linux 1.99.1, offline, local `target/`, 8 build jobs. Formatting and all-targets Clippy with `-D warnings` passed. The full host suite had 161 passed, 8 ignored and 1 failed. The sandbox reports UID 65534 for `/usr` where the existing lifecycle test expects 0. Excluding only that test gave 161 passed, 8 ignored. Approval for the unsandboxed rerun failed. To verify the outstanding assertion on the host, run

```sh
env CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=8 cargo +1.99.1 test --offline -p atrium-host --test lifecycle secure_dir_creates_0700_and_refuses_symlink_0755_and_other_owner -- --exact
```
