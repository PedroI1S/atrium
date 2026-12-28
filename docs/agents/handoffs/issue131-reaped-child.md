# issue131-reaped-child handoff

Worker: Claude Opus 5.6 · Branch `agent/opus/issue131-reaped-child` · Status: written. On macOS, `cargo fmt --all`, `cargo check --locked --tests -p atrium-checks -p atrium-host` and the new test of the helper pass. **No other test was run** (D-123), and nothing ran on Linux.

## Done
**`crates/atrium-checks/tests/m2s1_checks.rs`**
- `process_state(pid)` looks where it looked before (`/proc/<pid>/stat` on Linux, `/bin/ps` on macOS) and now also gives the start time. On Linux the process's name may be any bytes (round 1). It still panics on an error that says nothing about the process.
- `is_unreaped(identity)`: some process has the pid, in any state, and it started when the recorded child did. `Recorder::clear` and `dropped_runtime_terminates_child_and_keeps_recovery_record` use it.
- New test `a_child_is_unreaped_until_it_is_waited_for`: a living child, a zombie, a reaped one, and an identity with another start time while the pid is alive and while it is a zombie.

**`crates/atrium-host/tests/m2s1_pty.rs`**
- In `s10_a_living_member_is_never_missed_during_a_build`, a guard `Shell` kills and reaps the shell when the test fails. The kill comes first, so the wait can't hang on a stuck shell. It drops before the home folder. The checks are the same.

## Not the review's way on macOS
The review proposed `identify`, then `ps` with the parent's pid. `ps` alone does it, because it also shows the start time (`lstart`), for zombies too. So there is one look, no gap between two, and another child of the same test process with that pid isn't taken for ours either. `waitid` would be exact, but `atrium-checks` may not use `unsafe`.

## Gotchas
- `lstart` has whole seconds, so on macOS the start times are compared in seconds. A wrong match needs the pid to come back within the second in which the child started, after all the other pids were used.
- `/bin/date` turns `lstart` into seconds, with `TZ=UTC0` and `LC_ALL=C`. It runs only when `ps` found a process.
- macOS may hide an exiting process for an instant, before it is a zombie (`proc_refdrain`, see `supervise.rs`). If `ps` misses it then, `dev` missed it too: it asked the same `ps`. Nothing is lost, but this is not closed.
- Linux with `/proc` mounted `hidepid=1` refuses the stat of another user's process. The owner of `/proc/<pid>` then tells that it isn't our child; if the owner is ours or can't be told, the test panics. (On `dev`, `Recorder::clear` panicked there, and `dropped_runtime_...` failed because `/proc/<pid>` existed.) The owner is the effective user, so on such a mount a child of ours that became another user (a setuid program) would be missed. No test here starts one. This path was only type-checked: such a mount needs root.
- `dropped_runtime_...` still runs on Linux only, as on `dev`.
- The Linux code was type-checked on the Mac by swapping the cfgs for a moment; they are restored.

## To verify
The commands work in fish. Run the first three on macOS and on Linux (CI).

```
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-131 cargo clippy --locked -p atrium-checks -p atrium-host --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-131 cargo test --locked -p atrium-checks -p atrium-host --test m2s1_checks --test m2s1_pty
```

### Small changes that make a test fail
Undo each with `git checkout -- crates`. "Seen" was run on macOS; "expected" was not run.

| Point | Change | Result |
|---|---|---|
| 1 | `is_unreaped`: `\|(state, started)\| state != b'Z' && started == ...` | The new test fails with "it is a zombie" (seen) |
| 1 | First line of `Recorder::confirm`: `assert!(!is_unreaped(identity), "issue131: it lives");` | Every test that runs a check fails, for example `req3_run_sink_order`: the recorder's own identities are recognised (expected) |
| 2 | `is_unreaped`: `\|(_, started)\| started > 0`, so only the pid counts | The new test fails with "the pid is another process's" (seen) |
| 4 | See below | |

**Point 4.** In `s10_a_living_member_is_never_missed_during_a_build`, before `drop(shell.0.stdin.take());`:

```rust
assert!(what.is_empty(), "issue131: in the middle");
```

After that test, one that runs next in the same process:

```rust
#[test]
fn s10_a_living_member_then_no_zombie_is_left() {
    let me = std::process::id().to_string();
    let ps = Command::new("ps").args(["-A", "-o", "ppid=,stat="]).output();
    let ps = String::from_utf8(ps.expect("run ps").stdout).expect("text");
    let mine = |line: &&str| {
        let mut fields = line.split_whitespace();
        fields.next() == Some(&me) && fields.next().is_some_and(|stat| stat.starts_with('Z'))
    };
    assert_eq!(ps.lines().filter(mine).count(), 0, "issue131: a zombie");
}
```

```
env CARGO_TARGET_DIR=/Users/pedro/.t-131 cargo test --locked -p atrium-host --test m2s1_pty s10_a_living_member -- --test-threads=1
```

Both pass `cargo check`. All the results are expected, not run.

| Also change | Expected |
|---|---|
| nothing | The first test fails with "in the middle", the second passes |
| `Shell::drop` does nothing | Both fail, the second with "a zombie" |
| The shell's command ends in `read -r _; sleep 600` | As with "nothing": the stuck shell is killed |
| The same, and `Shell::drop` without the `kill` | The first test hangs in the cleanup; stop it by hand |
