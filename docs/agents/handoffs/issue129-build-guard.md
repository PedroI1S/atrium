# issue129-build-guard handoff

Worker: Claude Opus 5.6 · Branch `agent/opus/issue129-build-guard` · Status: written, **no test was run** (D-123). `cargo fmt --all` and `cargo check --locked --tests -p atrium-host` are clean on macOS.

## Done
Only `crates/atrium-host/tests/m2s1_pty.rs` changed.

- One guard, `Build`, next to `KillOnDrop`, serves both tests. `Build::start()` starts the 8 threads. Dropping it stops them and waits for them, on success and on panic.
- If a thread of the build panicked, the drop fails the test with "a thread of the build panicked". If the test is already failing, the drop adds no second panic, which would abort the whole run.
- Both tests call `drop(build)` where they stopped the build before. Rounds, assertions and their order are the same.

## Not done
Nothing is left open. Linux was not compiled here; the change has no code for one system only.

## Gotchas
- In `s10_a_living_member_...` a failing test now also waits for the threads. Before, it only told them to stop. The wait is one `true` per thread.
- When a test fails, its terminal or home folder is dropped before `build`, because `build` is declared first. So the build goes on during that cleanup (a `Home` waits up to 10 s), then ends. It was already so in the second test.

## To verify
The commands work in fish.

```
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-129 cargo clippy --locked -p atrium-host --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-129 cargo test --locked -p atrium-host --test m2s1_pty
```

### The test fails in its middle, and no thread stays
Temporary changes to `m2s1_pty.rs`; undo them with `git checkout -- crates`. They pass `cargo check`; the results below are expected, not measured.

1. In `s10_close_is_verified_during_a_build`, after `terminal.read_line_after("READY:").await;`:
   ```rust
   assert!(cleanups.len() < 5, "issue129: in the middle");
   ```
2. After that test, one that runs next in the same process and looks for `true` processes 100 times:
   ```rust
   #[test]
   fn s10_close_is_verified_then_nothing_is_left() {
       let me = std::process::id().to_string();
       let seen = (0..100)
           .filter(|_| {
               let pgrep = Command::new("pgrep").args(["-P", &me, "-x", "true"]).output();
               pgrep.expect("run pgrep").status.success()
           })
           .count();
       assert_eq!(seen, 0, "issue129: the build still runs");
   }
   ```

```
env CARGO_TARGET_DIR=/Users/pedro/.t-129 cargo test --locked -p atrium-host --test m2s1_pty s10_close_is_verified -- --test-threads=1
```

| Also change | Expected |
|---|---|
| nothing | The first test fails with "issue129: in the middle", the second passes |
| First line of `Build::drop`: `if std::thread::panicking() { return; }` (as before this task) | Both fail; the second with "the build still runs". This shows that the second test can see a thread that stays |

### A thread of the build panics
Undo the above. In `Build::start`, after the line with `Command::new("true")`, add `panic!("issue129: a builder");`.

- Run the filter `during_a_build`: both tests fail with "a thread of the build panicked".
- With change 1 as well, `s10_close_is_verified_during_a_build` fails with "issue129: in the middle", without "a thread of the build panicked", and the run isn't aborted.
