# Issue #69, first point · A process is recognised again after it runs another program

**This is a proposal. No code changed.** The fix needs a new field in a stored type (`ProcessIdentity`), a changed rule in `m1.md` §10, and kills a process that Atrium leaves alone today. The brief says to stop there (D-013).

## For Pedro to decide

1. **May recovery kill a recorded process that has run another program since, when the kernel's own number for it proves that it is the same process?** Recommended: yes. Today it goes on running, and what it could touch is blocked.
2. **What about Linux before 6.9, which has no such number?** Recommended: nothing changes there, so the executable must still match. The alternative is to accept pid, group, start time and boot id. That covers older systems too, but it rests on "practically impossible" rather than on a number that is never given twice.

## What is affected

Measured on macOS 27.0.1 with a small C program (deleted since). It started each command in its own group, looked at it at once and then every millisecond for 1.5 s, and killed only its own children. "Recorded" is the first look, which is when `spawn_recorded` looks.

| Started | Recorded | Runs then | Affected |
|---|---|---|---|
| `/bin/sh -c 'sleep 30'` | `/bin/sh` | `/bin/bash`, then `/bin/sleep` | yes |
| `/bin/sh -c 'sleep 30; :'`, `/bin/sh -c 'read x'` | `/bin/sh` | `/bin/bash` | yes |
| `/bin/zsh -c 'sleep 30'` | `/bin/zsh` | `/bin/sleep` | yes |
| `/bin/zsh`, waiting for input | `/bin/zsh` | the same | no |
| `/usr/bin/git`, also as `git` from the `PATH` | `/usr/bin/git` | `/Library/Developer/CommandLineTools/usr/bin/git` | yes |
| a script with `#!/usr/bin/env python3` | `/usr/bin/env` | Python, in two steps | yes |
| `/usr/bin/python3` | `/usr/bin/python3` | Python, in two steps | yes |
| a program whose second thread calls `exec` | the program | `/bin/sleep` | yes |

So on macOS this is the normal case, not a rare one:

- **Every check** starts as `/bin/sh -c` (`atrium-checks`, `runner.rs`), so its record is wrong almost from the start. #9's `follow` corrects the row while the daemon lives.
- **Every git process** that starts Apple's `/usr/bin/git`. Another git that comes first in the `PATH` (Homebrew's) isn't a stub.
- **An agent** installed as a script with `#!/usr/bin/env node`. On this Mac `claude` and `codex` are native programs, so they aren't affected (I looked at the files and didn't run them).
- **A terminal** whose user types `exec something`, or whose login shell is `/bin/sh`.

**Linux, from the sources only, nothing was run:**

- `sh -c 'sleep 3'`: affected. dash runs the last command of `-c` in its own place (`EV_EXIT` in `main.c`). bash does so too on macOS; I didn't check it on Linux.
- A `#!/usr/bin/env` script: affected. The kernel starts `env`, which calls `execvp`.
- `/usr/bin/git`: not affected. It is git itself, which starts other programs as children (`run_command` in `git.c`).
- **An executable that is replaced or deleted while it runs** (an update of the agent) is refused for the same reason: its path then ends in ` (deleted)`.

## What identifies a process

### Pid, group and start time

They all survive `exec` on both systems. On macOS that was measured. On Linux, `de_thread` in `fs/exec.c` gives the start time and the ids to the new first thread, and calls the start time the only record of a process's age across `exec`.

| | macOS | Linux |
|---|---|---|
| Start time | wall clock, microseconds | since boot, in ticks of 10 ms |
| Can another process get the same three? | Only if the clock is set back and it starts in the same microsecond with the same pid. Setting the clock needs root. | **Yes after a reboot**, by chance: pids and the clock both start again, and records outlive a reboot. Within one boot, only if every free pid is handed out within 10 ms. |

A process of the same user can come closer to that on Linux by occupying most pids, so that they come round sooner. It gains little, since it can already signal that user's processes itself. But it means that the three alone are no proof on Linux.

**So dropping the executable from the comparison isn't enough.** It would also trust old records more than today, which the brief forbids.

### What else survives `exec`

| | Use |
|---|---|
| **The kernel's number for the process** | **Proof**, see below |
| Session | Survives, but it is shared and its number is reused |
| Parent | Changes when the daemon dies, so it is useless here |
| Audit token's pid version (macOS) | **Changes at every `exec`** (measured: 1834607, 1834608, 1834609), so it can't be used |
| Pid namespace (Linux) | Survives, but it is shared by all its processes |

### The kernel's number

- **macOS: `p_uniqueid`,** which `pty.rs` already reads (`macos_unique`). A 64-bit counter goes up by one at each `fork`, under a lock (`forkproc` in `kern_fork.c`), and nothing sets it. `exec` keeps it: measured in every row above. In the sources, macOS 13 and later copy it explicitly, and in 11 and 12 `exec` keeps the process structure that holds it.
- **Linux 6.9 and later, 64-bit: the inode number of a pidfd.** The kernel gives each `struct pid` the next value of a 64-bit counter (`alloc_pid`; `pidfs_add_pid` in 6.18). `exec` keeps the `struct pid`, also from another thread (`exchange_tids`). Before 6.9 all pidfds share one inode, and on 32 bits numbers can repeat, so the code must check for `pidfs` and for 64 bits.
- **Both start again at each boot,** so the boot's id belongs to the number: `kern.bootsessionuuid` on macOS, `/proc/sys/kernel/random/boot_id` on Linux.

**A reused pid** therefore always has another number, or another boot. **A hostile process of the same user** can't choose its number. Being able to pick a pid (`CAP_CHECKPOINT_RESTORE`) doesn't help either. It can write a false record only if it can write Atrium's database, as today. What it loses is a way out: today `exec` is enough to escape recovery.

## The proposal

### Types (`atrium_host::supervise`)

```rust
pub struct ProcessIdentity {
    pub pid: u32,
    pub pgid: u32,
    pub start_time: u64,
    pub executable: PathBuf,
    /// Only in the record of a process that Atrium started. `None` in an older
    /// record, where the system has no such number, and from [`identify`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kernel_id: Option<KernelId>,
}

/// What the kernel gives to one process only, and what that process keeps when
/// it runs another program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KernelId {
    /// The boot that `number` belongs to (Linux `boot_id`, macOS
    /// `kern.bootsessionuuid`): it counts from the start again after each.
    pub boot: String,
    /// macOS: `p_uniqueid`. Linux 6.9 or later, 64-bit: the inode of a pidfd.
    pub number: u64,
}
```

- **Old records** read as `None`. An older daemon ignores the field. No migration: both columns hold JSON.
- **`identify` leaves it `None` on purpose.** The daemon's lock file and the peer checks use `identify`, and the app compares the two for equality (`upgrade.rs`, `examine`). If `identify` filled the field, a new app would refuse an older daemon, whose lock file doesn't have it. This way S16, `verify_app_peer` and `verify_daemon_peer` stay exactly as they are.
- **Only `identify_spawned` fills it,** while the child is unreaped, so the pid is certainly the child's.

### The rule

```rust
fn is_recorded(
    recorded: &ProcessIdentity,
    live: &ProcessIdentity,
    live_id: Option<&KernelId>,
) -> bool {
    (live.pid, live.pgid, live.start_time) == (recorded.pid, recorded.pgid, recorded.start_time)
        && match (&recorded.kernel_id, live_id) {
            (Some(recorded), Some(live)) => recorded == live,
            _ => live.executable == recorded.executable,
        }
}

/// For recovery: whether the recorded process still has its pid. `None`: nobody
/// has it. An error if the pid changed hands during the look.
pub(crate) fn recorded_lives(recorded: &ProcessIdentity) -> io::Result<Option<bool>> {
    let before = kernel_id(recorded.pid);
    let Some(live) = identify(recorded.pid)? else {
        return Ok(None);
    };
    // Several system calls, so the number is read on both sides of them.
    let id = match (before, kernel_id(recorded.pid)) {
        (Some(before), Some(after)) if before != after => {
            return Err(io::Error::other("the pid changed hands during the look"));
        }
        (Some(_), Some(after)) => Some(after),
        _ => None,
    };
    Ok(Some(is_recorded(recorded, &live, id.as_ref())))
}
```

`kill_recorded` and `kill_recorded_session` ask `recorded_lives` in place of `identify` and `live == *recorded`. Everything after that stays, including whom they signal.

| Record | Same pid, group and start time, and | Today | Proposed |
|---|---|---|---|
| any | another pid, group or start time | refused | refused |
| without a number | same executable | killed | killed |
| without a number | another executable | refused | refused |
| with a number | same number, another executable | refused | **killed** |
| with a number | another number or boot, same executable | killed | **refused** |
| with a number | the number can't be read now | by the executable | by the executable |

The fifth row is the only case that is `Verified` today and wouldn't be. It is another process, so killing it is a mistake that today's rule can make after a reboot of Linux.

### Reading the number

- **macOS:** `pty::macos_unique(pid)`, made `pub(crate)`, and `sysctlbyname("kern.bootsessionuuid")`.
- **Linux:** `pidfd_open`; then `fstatfs` must say `PID_FS_MAGIC` (`0x50494446`); then `st_ino` from `fstat`. Only with `target_pointer_width = "64"`.
- **Any failure is `None`,** which means today's rule.

### Text for the contracts

`m1.md` §10, the first sentence of **Recovery** becomes:

> **Recovery** after a daemon crash verifies each recorded leader before killing its group: its pid, group and start time, and the number that the kernel gave to that process (`KernelId`), which it keeps when it runs another program. Where the record or the system has no such number, the executable must match instead.

`m2-stage1.md` §3.5, under "atrium_host::supervise (new items …)":

> `pub struct KernelId { pub boot: String, pub number: u64 }   // ProcessIdentity gains #[serde(default)] kernel_id: Option<KernelId>; only spawn_group, spawn_recorded and Pty::spawn fill it, identify never does`

`m2-stage1.md` S13, **At start**, added at the end:

> A process that has run another program since it was recorded is still the recorded one if its `KernelId` matches (`m1.md` §10).

### Paths the change needs

- `atrium-host`: `src/supervise.rs`, `src/pty.rs` (one comparison and one `pub(crate)`), and the tests below.
- One more field in struct literals: `atrium-core/tests/store.rs` (3), `atrium-core/tests/m2s1_store.rs` (1), a test in `atrium-agents/src/claude/adapter.rs` (1), and on #9's branch `atrium-daemon/src/workspaces/tests.rs` (1).
- **#9's `follow`** (`atrium-daemon/src/checks/sink.rs`) writes what `identify` says over the row, which would erase the number. That isn't dangerous, but it brings back the old rule. `follow` isn't needed any more where there is a number. For older Linux it can stay if it copies `kernel_id` from the record it had. Its test expects the shell's record to be refused, which would change.
- Best done after #9 and #94 have merged.

## Tests for the change

| Test | Without the change |
|---|---|
| `is_recorded`, every row of the table (both systems, no process needed) | rows 4 and 5 fail |
| `sh -c 'exec sleep 60'` from `spawn_group`, once its executable has changed: `kill_recorded` is `Verified` and the process is gone | `Unverified` |
| The same process, with another start time, group, number or boot in the record: `Unverified`, and it lives | passes; a guard. It fails if the rule leaves that part out |
| The same process, with a record without a number: `Unverified`, and it lives | passes; a guard for old records |
| A record in today's JSON still reads, and one with the field reads back the same | the second half fails |
| A `#!/usr/bin/env` script | `Unverified` |
| The second to fourth tests for `kill_recorded_session`, with a shell that runs `exec` | as above |

On Linux before 6.9 the tests of a changed program must expect `Unverified`.

**Tests that change:**
- `adversarial_supervise.rs`: `unlinked_running_executable_is_rejected_by_kill_recorded_and_verify_app_peer` expects `Unverified` on Linux for a deleted executable. It would be `Verified`, so its record needs `kernel_id: None`. `kill_recorded_setsid_grandchild_and_unreaped_zombie_leader_boundaries` could run on macOS too. Eight literals get the field.
- `m2s1_pty.rs`: the wrong executable in `s13_recorded_session_that_doesnt_match_is_unverified_and_untouched` needs `kernel_id: None`, and two comparisons with `identify` must leave the field out.
- `supervise.rs`: one literal.

## Checked, and how to verify

- The types, the rule, `kill_recorded` with it, and the Linux reader were put into `supervise.rs` for a moment and type-checked on macOS with `env CARGO_TARGET_DIR=/Users/pedro/.t-69 cargo check -p atrium-host --tests`. The library and its unit tests compiled. Only the nine literals in `tests/` that lack the field failed. The macOS reader was a stub there, because `pty.rs` isn't owned here. All of it was taken out again.
- **Not run:** any test, and any of the proposed code. **Nothing was built or run on Linux.**
- This branch changes no code: `git diff --stat origin/dev...HEAD` shows only the brief and this note.
- Once the change is written, on both systems:

```sh
cargo fmt --all -- --check
env CARGO_TARGET_DIR=/Users/pedro/.t cargo clippy --locked --workspace --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t cargo test --locked -p atrium-host -p atrium-core -p atrium-agents -p atrium-daemon
```

## Not covered

- **Linux before 6.9** (Debian 12, Ubuntu 24.04 with its first kernel): as today, see question 2.
- **A process whose executable can't be read** stays `Unverified`, as `identify` fails before the number is asked.
- **A virtual machine put back to a snapshot** keeps its boot id and turns the counter back. The start time must still match. Today's rule has the same gap.
- **Between the look and the signal** the leader could end and its group id be reused. `kill_recorded` has that gap on `dev`, for a few microseconds, and this doesn't change it. Linux 6.9 could close it (`PIDFD_SIGNAL_PROCESS_GROUP`).
- A process that leaves its group, or a child that calls `setsid`: as today.
