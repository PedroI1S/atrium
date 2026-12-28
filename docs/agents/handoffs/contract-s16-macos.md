# contract-s16-macos handoff (rounds 4 to 9)

Worker: Claude Opus 5.6 · Branch `pedro/contract-s16-macos` · Status: written. `cargo fmt --all` and `cargo clippy -p atrium-host --all-targets -- -D warnings` pass on macOS. No test was run (D-123), and nothing ran on Linux.

## Done
- `docs/agents/reviews/contract-s16-macos-round4-astra.md`: Astra's review as posted on PR #45.
- `docs/contracts/m2-stage1.md`: §2 (07b, 18, 19, new 20), §3.5, S16 with its Test, §5 (the handshake's limits), §8, Appendix C.
- `crates/atrium-host/src/peer.rs`: comments, and the stubs `VerifiedDaemon::is_same_process`, `OwnDaemon` and `own_daemon`, and `PeerError::Closed`, which nothing returns yet. No behaviour.
- `docs/contracts/m1.md` is unchanged: the two contracts don't contradict each other. M1 §4 already asks for rule 1 before `replace` is acted on; m2 named the wrong function.

`drop_inherited_sockets` and `without_sockets` are declared in §3.5 only. `process.rs` and `inherit.rs` aren't in this task's paths, so they have no stub.

## Round 9's finding
Right. The interim rule's line no longer gives a text of its own: outcome and text are Linux's, except where the next line changes the text on both systems. "Couldn't verify" is "Atrium couldn't verify its daemon (…)".

| End | Its text |
|---|---|
| `verify_daemon_peer` fails | couldn't verify, with the path that the app looked for |
| the lock fails | couldn't verify, with the verified path and pid (next line) |
| the check gives no pid | couldn't verify, with the path that the check gave |
| the reply's `daemon_pid` is another | couldn't verify, with the verified path and pid (next line) |
| `connect`'s second check fails | the same, with the last path and pid that passed (next line); if `verify_daemon_peer` itself fails, only the path that the app looked for |
| a replacement has no pinned process | couldn't verify, with the path that the app looked for |
| `ATRIUM_DAEMON` names another daemon | its own: "ATRIUM_DAEMON points to …, but this app only accepts the daemon at …: unset it, or build the daemon there" |

Requirement 5 agrees: the code for `ATRIUM_DAEMON` stays, and only the constant that it reads changes. An ended peer is still unreachable at the first, second and fifth end, as on Linux, and has no text.

## Round 8's two findings
Both are right.

| # | What changed |
|---|---|
| 1 | The text names the process of the last `verify_daemon_peer` that passed on this connection. If a later one fails on the same connection, there is no pid: `LOCAL_PEERTOKEN` names whoever used the peer's end last, so on macOS it can be another process by then. On Linux it can't, but one rule for both is simpler |
| 2 | The table is the whole list. New lines: what the interim rule lets pass on macOS, the check without a pid among it, and the same process after an `exec` |

S16, its Test and M2S1-18's requirements were compared with the table, both ways. Every line of the table is in S16 or in a requirement. Found besides the two:
- the rest of what the interim rule skips changes with `MACOS_DAEMON_CHECK`, `ATRIUM_DAEMON` included, because `chosen_daemon` in `bridge.rs` reads the constant. It is in the same line as the missing pid;
- "the pinned process has exited" is a proof on Linux only: `exited` in `upgrade.rs` always answers no on macOS. No requirement changes that, so the definition now says "on Linux". The comment there ("before M2S1-18") suggests more than the contract asks.

## Round 7's five findings
All five are right. Round 6's two tables retold what `connect`, `Upgrade` and the start of the daemon do, in another order. "Unreachable or refused" now says that every end stays as on `dev`, except for the lines of one table.

| # | Closed because |
|---|---|
| 1 | The unsafe socket isn't named any more, so `verify_socket` still comes first |
| 2 | The failed start isn't named, so `is_transient_start_error` stays |
| 3 | The overtaken call isn't named, so `superseded` is still asked first. The new text for a replacement is an error like the others, which that look drops |
| 4 | The wait after the stop isn't named, so it is the same after a signal and after an answer |
| 5 | The ended peer on the fresh connection isn't named, so `same_daemon` still never answers `Gone` |

Each line that is gone was compared with the code. Most say what `dev` does, order aside. These didn't:
- **Dropped, `dev` stays:** the texts for a replacement without an answer, for one that gets a valid `Welcome` or an `Incompatible` of another version, for a protocol below 3 on a stable Linux install, for a lock that fails during the wait, and for a request to replace a daemon of the app's own version. Nothing in S16 needs them.
- **Kept as a change:** on macOS a check without a pid is refused once it is active, as on Linux today. It is in M2S1-18's requirement 2 and, since round 8, in the table.

M2S1-18 changes the tests on `dev` that compare a text or an outcome from the table, for example `a_full_daemon_is_never_reported_as_replaced` in `m2s1_client.rs`.

## Round 6's five findings
All five are right, checked against `connect`, `same_user`, `replace_hello` and `Upgrade` on `dev`.

| # | What changed |
|---|---|
| 1 | After the reply, a proven end counts only at the second look at the lock, which on macOS comes after `after_reply` passed. An error of `after_reply` is never a proof. One row for both |
| 2 | 07b writes the hostile versions of its macOS rows; 13b's sentence names it |
| 3, 4 | The user check keeps its text with the socket's path, as on `dev`. A replacement that isn't accepted has its own text, with only the fixed words |
| 5 | The two rows as proposed. The hook covers the other answers that can't be made from outside, too |

`PeerError::Closed` is new because the sentence "Quit that process and try again." depends on `ENOTCONN`, and `after_reply` had no way to say it.

### Rule and row
Each rule of S16's step 7, the four rules and "Unreachable or refused", with the Test row that fails without it. **New** means that the rule had no row before round 6.

| Rule | Row |
|---|---|
| 7.1: none of 0, 1 and 2 is the connection | the program's descriptor 0, 1 or 2 |
| 7.1: not open, not a socket or another kind isn't it | **new:** a file, a pipe, another Unix socket, none open: accepted |
| 7.1: another error, another size or no peer leaves it open; 7.2: then `EAGAIN` is a failure | **new:** the hook |
| 7.2: the look comes after all three descriptors | `before_hello` held between its two reads |
| 7.2: right before `Hello`, with no wait between | none. A test would have to put the wait there itself. `before_hello` isn't async; the review of M2S1-18 looks at the line after it |
| 7.2: bytes are a failure, also after a close | the reply waits before `Hello`, also when its sender has closed |
| 7.2: the end of the stream is unreachable | the peer that closes before `Hello` |
| 7.2: `ECONNRESET` is unreachable; any other error is a failure | **new:** the hook. Neither was seen on a Mac |
| 7.3: the whole token, after the first frame is whole | a child replies; the program runs again by `exec` |
| 7.3: `ENOTCONN` is a failure | an `Incompatible` followed by a close |
| 7.3: any other error is a failure | **new:** the hook |
| 7.3: before anything in the frame is parsed or shown | the refused reply, each kind of frame |
| 7.3: not a control frame, or over the limit | **new:** two more frames in that row |
| 7.3: on the same connection | none of its own. Another connection has another last user only in an attack; `CheckedPeer` carries its own connection's check (18, requirement 2) |
| Rule 1: nothing before `Hello`, also when full | it sends nothing before `Hello` |
| Rule 2: half-close, then wait for the client, at most `REFUSAL_CLOSE_WAIT`, not longer if it keeps sending | after `Incompatible` the client reads the end of the stream |
| Rule 2: within `REFUSAL_PATIENCE`, else closed at once | **new:** a write that fails, and one that is held |
| Rule 2: a buffer of fixed size | none. Memory isn't something a test here can see reliably; the review of M2S1-19 looks at it |
| Rule 2: `FINISH_PATIENCE` for all together | it stops within its limits in each of the waits |
| Rule 3: before the arguments and any output | `--help` with a socket as descriptor 1 |
| Rule 3: before a thread or another file | **new:** the first statement of `main`, read from its source |
| Rule 3: what is replaced, closed and kept, a listener included | the row with descriptors 0, 1, 2, 20 and above 1,000; the listener is **new** |
| Rule 3: a failure exits and writes nothing | the hook in `drop_inherited_sockets` |
| Rule 4: no program that is started has a copy | each start place; the source list; for `Pty::spawn`, `req2_no_fd_above_2_leaks_into_the_shell` in `m2s1_pty.rs`, there already |
| Rule 4: takes no lock | **new:** a start finishes while another child is held |
| Rule 4: accepting never waits for a start | none. `server.rs` isn't M2S1-20's, so a lock around `accept` would be a change that its review sees |
| Rule 4: passes its listener and connections to nobody on purpose | none of its own. The start places' row and the source list cover starts; nothing in `atriumd` sends a descriptor over a socket, and a test can't prove that nothing ever will |
| Every end that isn't named stays as on `dev` | the tests on `dev`, for example in `connection.rs`, `socket.rs`, `m2s1_client.rs` and `upgrade.rs` |
| Table: `own_daemon()` failed | its file deleted before the call; the table's row |
| Table: the pid in the text | **new** on Linux for the text: the table's row. The refusals themselves: the fabricated handshake, the lock file that names another process |
| Table: what the interim rule lets pass | S16's rows for steps 1 to 6, the lock and the fabricated handshake, on macOS; no pid, no pinned process and `ATRIUM_DAEMON`: the table's row |
| Table: the same process after an `exec` | the replacement row: it gets no `Hello` |
| Table: `before_hello` gives `Closed` | the peer that closes before `Hello` |
| Table: `before_hello` or `after_reply` fails, and the sentence after `Closed` | the rows of 7.1 to 7.3 above; the text: the table's row |
| Table: not a control frame, over a limit, or not parsed | **new:** the refused reply; the text: the table's row |
| Table: only "replacement accepted" counts, and an unknown word isn't shown | the replacement row; the unknown word is **new** |
| An error of `after_reply` is no proof of an end; an end at the second check is | **new:** the peer ends between its reply and that check; for the error, an `Incompatible` followed by a close |
| Refused: no command, no signal, no other try until asked | on `dev`: `s16_unverified_daemon_gets_no_command`, `a_refusal_by_the_check_is_never_tried_again`; "nothing is killed" in S16's rows |

## Round 5's nine findings
All nine are right. 3 is answered in another way than proposed. Rounds 6 and 7 replaced 8's texts by one table.

| # | What changed |
|---|---|
| 1 | M2S1-18 owns `m2s1_client.rs` and `m2s1_bridge.rs` on both systems, fixtures included |
| 2 | `own_daemon()` gives the install and the daemon's path from one look at the app's path. Owner: M2S1-18, which removes `own_install()`. `DaemonInstall` is unchanged |
| 3 | No lock any more, so nobody waits. See below |
| 4 | The row holds `before_hello` between its two reads |
| 5 | Rows for a waiting byte and for descriptor 2, which `verify_app_peer` alone accepts, and one for binary frames. For other messages `m1_65_app_peer_holder.rs` has the row already |
| 6 | One row for each place that starts a program, both adapters named. `bind` needs none now |
| 7 | A hook makes `drop_inherited_sockets` fail; `atriumd` must exit without output |
| 8 | Two texts, word for word: the path always, the pid once `verify_daemon_peer` passed. After `ENOTCONN` one sentence more |
| 9 | The sentence as proposed |

**Finding 3, why no lock.** With a lock, some runtime worker always waits. Put `accept` on its own thread and let a waiting accept go first: the next start on a worker then waits behind it for the slow one. So the child does the work instead. Between `fork` and `exec` it marks every socket it got close-on-exec, as `Pty::spawn`'s child already does for all descriptors. A socket that was half made at the `fork` is one of them. Only sockets, because `inherit` (#67) passes a file on purpose. There is no order to state and no primitive to choose, `server.rs` stays out of M2S1-20, and 07b doesn't wait for it.

The price: the standard library then uses `fork` and `exec` in place of `posix_spawn`, about 2 ms more for each start here. M2S1-20 measures it in a loaded `atriumd`.

## Round 4's ten findings

| # | Answer | What the contract says now, or why not |
|---|---|---|
| 1 | Taken, smaller | The standard streams are checked first, then one look at what waits, right before `Hello`. A second look isn't needed: bytes stay in the socket until they are read. S16 says what step 7 shows and what stays open |
| 2 | Taken, as a new task | S16 rule 4 and M2S1-20, before `MACOS_DAEMON_CHECK` is set |
| 3 | Taken | `verify_app_connection` is needed for `replace`. S16 says who may ask, and the order: answer, half-close, stop. 07b also keeps `still_holds` for every later message |
| 4 | Taken | M2S1-18 owns the client's side on both systems. Each `CheckedPeer` carries the rest of its own connection's check |
| 5 | Taken, own numbers | One value per wait, in §5. The client's limit is 14 s, not Astra's 18 s or more: the app's `Hello` is already there when its wait for a place ends, so `HELLO_TIMEOUT` isn't part of the sum |
| 6 | Taken | Two groups of 8 without a place. The accept loop sorts a connection before it takes a permit. N11 is worded as what the check before `Hello` can promise |
| 7 | Partly taken | Already right on `dev`: the banner, the retry on "too many clients", `CheckError::Gone`. Taken: unreachable or refused, "replacement accepted", the text after `ENOTCONN`, and "nothing is killed" no longer promises what the daemon does |
| 8 | Taken | One call at the app's start, `own_daemon()` |
| 9 | Taken | `drop_inherited_sockets`, one function with a choice for the app (#61) and the daemon. A failure ends `atriumd` without output |
| 10 | Taken | More Test rows, with the order forced. A test program stands in for `atriumd` where rule 3 would hide what the app checks. A real foreign-owned file still needs root; the rule itself is tested with made-up owners |

Nothing got weaker, and no security or approval default changed (D-013).

## Who owns what now
- **New: M2S1-20**, "`atriumd` keeps its connections to itself": `without_sockets` in `atrium-host/src/inherit.rs`, with `DescriptorList` moved there from `pty.rs`; its use in `supervise.rs` (`spawn_recorded`), both `atrium-agents` adapters (version queries) and `atrium-daemon/src/upkeep.rs` (`CommandNotifier`); one new test file. It depends on nothing open and can run beside 19.
- **`server.rs`:** 19, then 07b, as before round 4.
- **`connection.rs` (client):** 19 for `ANSWER_TIMEOUT` and the tests that compare it, then 18 for the rest.
- **To 18, on both systems:** `own_daemon`, the check's types in `atrium-client/src/lib.rs`, `upgrade.rs`, the named parts of `bridge.rs`, and the test files `m2s1_client.rs` and `m2s1_bridge.rs`. It had only the macOS arms and rows.
- **To 07b:** the whole of the daemon's `replace`.
- **To 19:** the tests of the bounds in `atrium-daemon/tests/socket.rs`, and the `test-support` dev-dependency in `atrium-daemon/Cargo.toml`.

## Tried on this Mac (macOS 27, Darwin 27.0.0)
Own small programs in a temp folder, removed afterwards.

1. **Round 4, finding 1.** A child queues a reply after an empty first look; the parent then uses the connection through its descriptor 2 and replaces that by `/dev/null`. The old step 7 accepts it. A look right before `Hello` sees the bytes. One run.
2. **A socket in a started program.** Tokio 1.54.1's listener and `tokio::process::Command`, two workers, 15 s a run, connections from a separate process, two runs each. The load is far above real use: it shows that the gap exists, not how often it is hit.

   | | started | with a socket |
   |---|---|---|
   | nothing done | 1,892 and 2,038 | 13 and 13 |
   | the child marks its sockets | 1,261 and 1,211 | 0 and 0 |

   Without any race, a socket that is open and not close-on-exec reaches the program; with the mark it doesn't.
3. **A start that takes 2 s,** with an accept loop that wakes every 20 ms and a 10 ms timer, two workers, two runs each. Longest gap of the timer: 1,994 and 1,993 ms with a lock around `poll_accept` and the start, 16 and 25 ms with the mark.
4. **Cost of a start** (`/usr/bin/true`, 300 each, from a small process): 0.5 ms, and 2.6 ms with the mark.
5. **The token.** A child that only sets the flag on a socket doesn't become its last user; one that sends does.
6. **A peer that closed.** The look gives the end of the stream, `LOCAL_PEERTOKEN` gives `ENOTCONN`, also for a connection that was never accepted. If the peer wrote first, the look gives the bytes.

Not tried: `drop_inherited_sockets`, `ECONNRESET`, and the cost of a start in a real `atriumd`.

## Gotchas
- A unit test in `connection.rs` reads `APP_PLACE_WAIT` out of `server.rs`'s source text. M2S1-19 changes that line, so it has to change the test too.
- Rust's standard library opens closed descriptors 0 to 2 before `main` (seen), so the part of M2S1-19's row about them passes without its code. `drop_inherited_sockets` does it anyway, so as not to rest on that.
- With too few descriptors allowed, a Rust program is aborted instead of reaching its own error (seen). So the failure of rule 3 can't be forced from outside, and its row needs the hook.
- `replace_hello` in the client takes nearly every `Incompatible` for a yes today, "unverified client" included, and then waits up to 45 s for the lock.
- `same_daemon` in `upgrade.rs` compares `ProcessIdentity`, which doesn't change when a process runs the same file again by `exec`. That is what `is_same_process` is for.
- Between 18 and 07b no daemon says "replacement accepted", so no replacement works, as on `dev` today: only the error comes sooner.

## For the orchestrator
1. **Open the issue for M2S1-20** (depends on nothing open), and add it to #11's dependencies. #8 doesn't need it.
2. **#46:** its text has the old scope. It also gets `ANSWER_TIMEOUT` in the client and the bounds' tests, and #44, which it waits for, is merged.
3. **#116** needs `server.rs` and changes the very wait that #46 rewrites. `APP_PLACE_WAIT` grows from 6 to 10 s, so a closed app would keep its place longer. Best done with #46 or right after it, before #8.
4. **#11** also asks for macOS 14.2 as the minimum in the bundle and a README. §2 doesn't give M2S1-18 those paths. I left that alone.
5. The two adapters are in M2S1-16's possible paths. §2 says that M2S1-20 doesn't touch them while 16 has them.

**Already on `dev`, each needs an issue of its own (rounds 5 and 8):**
- On macOS the app's own connection has the same gap when the app starts a program (`lifecycle.rs`, `links.rs`, `snapshot.rs`). The same mark would close it, but these places use the standard library's `Command`, so `without_sockets` needs a variant for that.
- On Linux the client puts the parser's message of a bad first frame into the window's text (`connection.rs`).
- A half-closed connection counts as an ended peer when a check has failed (`closes` in `upgrade.rs`). A process of the user that answers `Incompatible`, closes only its sending half and fails the second check is tried again for ever instead of refused. It gets nothing but `Hello`.

No decision of the project owner is needed.

## To verify
The commands work in fish.

```
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-45 CARGO_BUILD_JOBS=2 cargo clippy --locked -p atrium-host --all-targets -- -D warnings
git diff 0a4c1d5c --stat
```

The last one names the three files under "Done" that changed, this one and the reviews of rounds 5 to 9, nothing else.
