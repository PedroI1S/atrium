# issue67-git-leftovers review, round 2 (Neon)

## Verdict

**approve**

## Findings

None. Both findings from round 1 and the round-1 "Already on dev" tie-break are cleanly fixed, and no new issues were introduced in the rework.

## Already on dev

None remaining in the touched paths. The round-1 tie-break at [runner.rs](../../../crates/atrium-git/src/runner.rs#L323-L330) (cancel/deadline racing with `intent` settling) is now routed through `clear_unstarted` with the same 2-second `RECORD_CLEAR_TIMEOUT`.

## Checked and fine

- **Round-1 finding 1 (245–255-byte branch names):** [repository.rs](../../../crates/atrium-git/src/repository.rs#L272-L286) adds `branch_tip` (using `commit_of` without re-applying `semantic` to the `refs/heads/` prefix), wired into `create_branch`, `delete_branch`, `add_worktree_at`, and `merge_spec_impl` (both `branch` and `into`). `push_spec_impl` and `push_impl` keep the 255-byte cap on `PushSpec.dest_ref` (244-byte branch max), `commit_info` omits `branch` over 255 bytes, and `status` omits `upstream` over 255 bytes. Covered at 244, 245, 255, and 256 bytes (1-byte and 3-byte UTF-8) in [issue67.rs](../../../crates/atrium-git/tests/issue67.rs#L114-L185).
- **Round-1 finding 2 & `unsafe` safety (`atrium-host::inherit` + `nameless`):**
  - [inherit.rs](../../../crates/atrium-host/src/inherit.rs#L16-L27) runs only `file.as_raw_fd()`, async-signal-safe `libc::fcntl(fd, F_SETFD, 0)`, and non-allocating `io::Error::last_os_error()` between `fork` and `execve`. `FD_CLOEXEC` is never cleared in the parent.
  - `command` owns `file` inside its `pre_exec` closure until dropped (`spawn_recorded` consumes `command` by value and drops it on both `Ok` and `Err`), so a failed spawn (before `fork`, in `pre_exec`/`execve`, or in Tokio registration) closes the parent's fd cleanly, and spawning the same `Command` twice remains sound with no double-close or fd use-after-close.
  - `spawn_recorded` ([supervise.rs](../../../crates/atrium-host/src/supervise.rs#L71-L111)) remains sound on `fork` + `exec` on both Linux and macOS: `std` applies `process_group(0)` before `pre_exec` and waits on the `O_CLOEXEC` exec-error pipe until `execve` installs the new image (`pgid == pid` and the new executable are visible immediately; fast-exiting children still take `platform_zombie_timings`; `fcntl` errors return with `errno` after std reaps the child and map to `Cleanup::Verified`).
  - [commit.rs](../../../crates/atrium-git/src/commit.rs#L575-L584) (`nameless`) opens a separate `O_RDONLY` handle at offset 0, unlinks via `path.close()?` before writing anything, writes through the `O_RDWR` handle and drops it. Preserves S5's exact command shape (`git commit --only -F - --pathspec-file-nul --pathspec-from-file=/dev/fd/<n>`), handles large pathspec lists without pipe deadlock, and works with both Linux `/proc/self/fd` re-open and macOS `/dev/fd` duplication. Hook inheritance, same-user `/proc/self/fd` reopen on Linux, missing `/dev/fd`/`/proc`, and the brief empty-file window before unlink are accurately documented in [issue67-git-leftovers.md](../../../docs/agents/handoffs/issue67-git-leftovers.md).
- **Cancel/deadline while `intent` is pending or settling ([runner.rs](../../../crates/atrium-git/src/runner.rs#L226-L330)):** `clear_unstarted` bounds both paths to `RECORD_CLEAR_TIMEOUT` (2 s), detaches on timeout so clearing continues without hanging cancellation, never double-clears or clears a later run's autoincrement key, and preserves `Cancelled { cleaned: true }` and `Deadline`.
- **Snapshot folder & killed-daemon leftovers ([snapshot.rs](../../../crates/atrium-git/src/snapshot.rs#L210-L236)):** `atrium-git-` prefix without temp-dir pattern sweeping; moving `TempDir` into the `blocking` closure avoids removing the directory while `copy_index` is still writing; the handoff accurately describes what a killed daemon still leaves.
- **Tests, docs, and owned paths:** All round-1 and round-2 tests ([inherit.rs](../../../crates/atrium-host/src/inherit.rs#L36-L81), [commit.rs](../../../crates/atrium-git/src/commit.rs#L620-L629), [runner.rs](../../../crates/atrium-git/src/runner.rs#L702-L824), [issue67.rs](../../../crates/atrium-git/tests/issue67.rs)) test their target behavior, fail without their fixes, avoid flaky timing assumptions, and clean up children and temp files. Comments, numbers, and handoff match the code, and worker commits touch only the brief's owned paths (`crates/atrium-git/**`, `crates/atrium-host/src/inherit.rs`, the `pub mod inherit;` line in [lib.rs](../../../crates/atrium-host/src/lib.rs#L18), and [issue67-git-leftovers.md](../../../docs/agents/handoffs/issue67-git-leftovers.md)).
