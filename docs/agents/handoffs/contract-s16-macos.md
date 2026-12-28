# contract-s16-macos handoff (round 4)

Worker: Claude Opus 5.6 · Branch `pedro/contract-s16-macos` · Status: written. `cargo fmt --all` and `cargo clippy -p atrium-host --all-targets -- -D warnings` pass on macOS. No test was run (D-123), and nothing ran on Linux.

## Done
- `docs/agents/reviews/contract-s16-macos-round4-astra.md`: Astra's review as posted on PR #45.
- `docs/contracts/m2-stage1.md`: §2 (07b, 18, 19, new 20), §3.5, S16 with its Test, §5 (the handshake's limits), §8, Appendix C.
- `crates/atrium-host/src/peer.rs`: comments, and the stub `VerifiedDaemon::is_same_process`. No behaviour.
- `docs/contracts/m1.md` is unchanged: the two contracts don't contradict each other. M1 §4 already asks for rule 1 before `replace` is acted on; m2 named the wrong function.

`drop_inherited_sockets`, `spawning` and `making_socket` are declared in §3.5 only. `process.rs` isn't in this task's paths, so they have no stub.

## The ten findings

| # | Answer | What the contract says now, or why not |
|---|---|---|
| 1 | Taken, smaller | The standard streams are checked first, then one look at what waits, right before `Hello`. A second look isn't needed: bytes stay in the socket until they are read, so the last look sees all that an earlier one would. S16 says what step 7 shows and lists what stays open |
| 2 | Taken, as a new task | S16 rule 4 and M2S1-20, before `MACOS_DAEMON_CHECK` is set. One lock: accept and bind on one side, process starts on the other |
| 3 | Taken | `verify_app_connection` is needed for `replace`. S16 says who may ask, and the order: answer, half-close, stop. 07b also keeps `still_holds` for every later message |
| 4 | Taken | M2S1-18 owns the client's side, with `atrium-client/src/lib.rs`, on both systems. Each `CheckedPeer` carries the rest of its own connection's check |
| 5 | Taken, own numbers | One value per wait, in §5. The client's limit is 14 s, not Astra's 18 s or more: the app's `Hello` is already there when its wait for a place ends, so `HELLO_TIMEOUT` isn't part of the sum |
| 6 | Taken | Two groups of 8 without a place. The accept loop sorts a connection before it takes a permit. N11 is worded as what the check before `Hello` can promise |
| 7 | Partly taken | Already right on `dev`: the banner, the retry on "too many clients", `CheckError::Gone`. Taken: unreachable or refused, "replacement accepted", the text after `ENOTCONN`, and "nothing is killed" no longer promises what the daemon does |
| 8 | Taken | `own_install()` is called once at the app's start; the daemon's path comes from it. `peer.rs`'s comment claimed `proc_pidpath` already; it now says that M2S1-18 brings it |
| 9 | Taken | `drop_inherited_sockets`, one function with a choice for the app (#61) and the daemon. A failure ends `atriumd` without output |
| 10 | Taken | More Test rows, with the order forced. A test program stands in for `atriumd` where rule 3 would hide what the app checks. A real foreign-owned file still needs root; the rule itself is tested with made-up owners |

Nothing got weaker, and no security or approval default changed (D-013).

## Who owns what now
- **New: M2S1-20**, "`atriumd` keeps its connections to itself". `spawning` and `making_socket` in `atrium-host/src/process.rs` (after 19); their use in `supervise.rs` (`spawn_recorded`), both `atrium-agents` adapters (version queries), `atrium-daemon/src/upkeep.rs` (`CommandNotifier`) and `server.rs` (`bind`, `serve`); two new test files.
- **`server.rs`:** 19, then 20, then 07b. It was 19, then 07b.
- **`connection.rs` (client):** 19 for `ANSWER_TIMEOUT` and the tests that compare it, then 18 for the rest, on both systems.
- **To 18, on both systems:** the check's types in `atrium-client/src/lib.rs`, `upgrade.rs`, and the named parts of `bridge.rs`. It had only the macOS arms.
- **To 07b:** the whole of the daemon's `replace`.
- **To 19:** the tests of the bounds in `atrium-daemon/tests/socket.rs`.

## Tried on this Mac (macOS 27, Darwin 27.0.0)
Own small programs in a temp folder, removed afterwards.

1. **Finding 1's order.** A child queues a reply after an empty first look; the parent then uses the connection through its descriptor 2 and replaces that by `/dev/null`. The old step 7 accepts it: the descriptors are clean, and the last token is the parent's. A look right before `Hello` sees the bytes. Without the child's reply, everything is empty and accepted. One run.
2. **Finding 2's race.** Tokio 1.54.1's listener and `tokio::process::Command`, two worker threads, 15 s a run, connections from a separate process:

   | | accepted | started | children with a socket |
   |---|---|---|---|
   | no lock | 528,586 | 1,094 | 15 |
   | no lock | 600,044 | 1,023 | 22 |
   | lock | 559,198 | 1,038 | 0 |
   | lock | 583,027 | 1,086 | 0 |

   This load is far above real use. It shows that the gap exists, not how often it is hit. Zero in two runs isn't a proof either; the lock's reason is that the two steps can't overlap a start. M2S1-20's test forces the overlap instead of waiting for it.
3. **A peer that closed.** The look gives the end of the stream, `LOCAL_PEERTOKEN` gives `ENOTCONN`, also for a connection that was never accepted. If the peer wrote first, the look gives the bytes.

Not tried: `drop_inherited_sockets`, `ECONNRESET`, and whether the lock costs anything measurable.

## Gotchas
- A unit test in `connection.rs` reads `APP_PLACE_WAIT` out of `server.rs`'s source text. M2S1-19 changes that line, so it has to change the test too.
- `making_socket` goes around each `poll_accept`, never around `accept().await`: held over an `.await` it would stop every process start until somebody connects.
- `replace_hello` in the client takes nearly every `Incompatible` for a yes today, "unverified client" included, and then waits up to 45 s for the lock.
- `same_daemon` in `upgrade.rs` compares `ProcessIdentity`, which doesn't change when a process runs the same file again by `exec`. That is what `is_same_process` is for.
- Between 18 and 07b no daemon says "replacement accepted", so no replacement works, as on `dev` today: only the error comes sooner.

## For the orchestrator
1. **Open the issue for M2S1-20** (depends on #46), and add it to #8's and #11's dependencies.
2. **#46:** its text has the old scope. It also gets `ANSWER_TIMEOUT` in the client and the bounds' tests, and #44, which it waits for, is merged.
3. **#116** needs `server.rs` and changes the very wait that #46 rewrites. `APP_PLACE_WAIT` grows from 6 to 10 s, so a closed app would keep its place longer. Best done with #46 or right after it, before M2S1-20. The contract only says that it takes a turn.
4. **#61** calls `drop_inherited_sockets(Keep)`. The app starts programs too, and its own connection has the same gap as finding 2 on macOS (`connect`, then close-on-exec). M1's `still_holds` is the daemon's guard there. Nobody owns that gap; it needs an issue of its own or a line in #61.
5. **#11** also asks for macOS 14.2 as the minimum in the bundle and a README. §2 doesn't give M2S1-18 those paths. I left that alone.
6. The two adapters are in M2S1-16's possible paths. §2 says that M2S1-20 doesn't touch them while 16 has them.

No decision of the project owner is needed for the contract itself.

## To verify
The commands work in fish.

```
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-45 CARGO_BUILD_JOBS=2 cargo clippy --locked -p atrium-host --all-targets -- -D warnings
git diff 0a4c1d5c --stat
```

The last one names the three changed files under "Done" and this one, nothing else.
