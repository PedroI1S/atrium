# issue82-old-socket-file handoff

An old socket file no longer passes for the new daemon being ready, and a start that fails for good is shown with its reason. **I ran no test** (D-123). Only `cargo fmt --all` and `cargo check --tests -p atrium-host -p atrium-client -p atrium-app` ran, on macOS, without warnings.

## Review round 1
- **Finding 1 (a question costs a full daemon a place for 6 s): fixed.** Neither side asks a daemon that may be full any more. The host never asks one that was there before the start. The client uses what its attempt just before the start found, and asks only if nobody listened then.
- **Finding 2 (a listener without a name is asked every 10 ms): fixed.** "Somebody, but unnamed" is now its own answer, and that file is remembered too. The remembered file is forgotten once it is gone.

## Round 2: a test that failed now and then
Neon approved round 2 with no findings. `another_daemon_that_closes_at_once_is_asked_once` then failed once ("round 10: asked again"). Only tests, comments and this handoff changed.

- **Cause, measured by the orchestrator on macOS:** while a socket is being bound, its file gets a second ctime about 20 µs after the first, with the same inode. After `bind` has returned, nothing changes it. A poll that reads the file inside `bind` remembers the first ctime, and the next poll asks once more. This wasn't caught inside the test itself, but it fits the failure.
- **In use it is harmless:** a daemon that is just coming up gets one or two questions more, never one at every poll, and it isn't full yet.
- **The tests now allow 3 questions** (`FEW`): one for each of the two ctimes, and one to spare. With a question at every poll there are well over ten in the 200 ms watched. The test with the listener that closes at once is now called `…_is_not_asked_at_every_poll`. It closes every connection at once, not only the first: one that waits to be accepted has a name, which would hide the defect.
- **"The one from before was asked" stays strict:** the test's `bind` has returned before the start reads the file, and the file is removed only after the check. `unlink` may change the ctime too, but by then the listener has closed, so a question is refused and nobody counts it. `atriumd` also closes its listener before it removes its file.
- **Why the file isn't read again after the question:** the new daemon may have bound its own by then, and would be remembered as somebody else.

## What changed
**`crates/atrium-host/src/lifecycle.rs`, `spawn_detached_wait`**
- **Ready means that the new process itself listens on the socket.** The function connects, asks the system which process listens there, and compares its pid with the child's. The child isn't reaped before the function answers, so its pid can't belong to anybody else.
- So `Ok` never depends on the file: not on its age, its inode, or who removes it and when.
- **A daemon from before the start is never asked.** A question from the app can hold one of a full daemon's 8 places for refusals for 6 s, because `without_place` doesn't notice that the other side has closed. The file at the path is remembered before the spawn, and isn't asked about. This is safe: `atriumd` removes the old file under its lock and then binds (`InstanceLock::acquire`, `server::bind`), so its own file is always a new one.
- **Another daemon that comes up during the start is asked once for each state of its file**, not at every poll. It isn't full yet. Usually that is one question. It can be two or three, because the file's ctime changes inside `bind` (macOS) and with the `chmod` right after it. One that closes at once (macOS) or has a full queue (Linux) has no name, and is remembered as well.
- **The new daemon isn't taken for somebody else:** between `bind` and `listen` the connection is refused, which counts as nobody, and it is asked again. Once it listens, it has a name.
- The file is remembered by device, inode and time of last change. If a new file ever matched all of these, the answer would come at the deadline: later, not wrong.
- **An exit before the deadline is always noticed**, also when the waiting thread runs late: the clock is now read before the process is looked at. This holds with and without a log.
- The connection is made by tokio, without blocking, in a short thread of its own. On Linux a blocking one would hang on a daemon that hangs with a full queue.

**`crates/atrium-client/src/connection.rs`**
- `socket.exists()` is gone from `is_transient_start_error`. Instead, a start error passes if somebody listens.
- **An attempt now says whether somebody listened:** `Ended::Absent` (nobody) is split off from `Ended::Unreachable` (somebody, but no handshake). Both do what `Unreachable` did. If somebody listened, the error passes without a question. If nobody did, the client connects once, for a daemon that came up meanwhile; that one isn't full.
- **If the daemon that listened has ended since,** the error passes once. The next start (0.75 s after the first) finds nobody and its error is shown.
- Another daemon's lock passes as before. `InvalidInput` is final as before.
- The comment on `starts` gave the old behaviour as its reason, so it changed. The code of `starts` didn't.

No signature changed.

## How each case is told apart
| Case | What tells it | Result |
|---|---|---|
| A crashed daemon's file, and the new daemon fails for a reason of its own | No lock message, and the connection is refused | **Failed**, with the reason (before: passing) |
| The same, and no file | The same | Failed, as before |
| The hook refuses to start anything | `InvalidInput` | Failed, as before |
| Another daemon is starting and has the lock | The new daemon's message, "another daemon is already running" | Passes |
| Another daemon is running | The lock message. If the new one failed before it got to the lock: the attempt before the start was accepted | Passes, without a question |
| Another daemon came up during the start | The lock message, or else the client's one question is accepted | Passes |
| A daemon listened at the attempt and has ended since | The attempt was accepted; at the next start nobody listens | Passes once, then **Failed** |
| Another daemon is ending and still has the lock (#76, #78) | The lock message. The hook now sees it, where it used to answer `Ok` at once | Passes; started again after 0.75 s, as before |
| An ending daemon has let go of the lock | The new daemon gets the lock and listens | `Ok` |
| A daemon closed before it was named (#76), or was gone when checked (#79) | `Unreachable`, which runs the hook. Then one of the rows above | As above |
| A full daemon (#60) | `Unreachable`: it was there. The new one meets the lock, or fails before it | Passes, and neither the host nor the client takes a place for a question |
| The new daemon is alive and doesn't listen by the deadline | It hasn't exited | `Ok`, as before; if it ends later, a later start says why |

**One case is shown and not passed over:** the new daemon fails for a reason of its own before it gets to the lock, while another one is starting or ending and doesn't listen.
- **Ending:** nothing would run afterwards, so the reason is right.
- **Starting:** the other daemon may still come up, and the window then shows the failure until the user tries again. On `dev` this was already so when there was no socket file. Both daemons make the same checks on the same folders, so it should be rare.
- The client can't see the lock: neither it nor `spawn_detached_wait` is given its path. Testing it would also mean taking it for a moment, and a daemon starting just then would end because of that.

## Speed
A start with an old file now goes like one without: the hook answers when the daemon listens (checked every 10 ms), and the client connects after its usual 50 ms. Before, the hook answered at once and the client met the daemon on its backoff. By reading the code, one start can be up to about 60 ms later than before, and others are earlier (a daemon ready after 160 ms: about 220 ms instead of 350).

Round 1 changes nothing here, except that an old file now costs no connection at all while the daemon starts. A failure right after another daemon ended is shown one start later than it could be: 0.75 s after the first attempt, up to about 20 s when the client has been trying for long (the schedule of #78).

## Tests
| Test | What it shows |
|---|---|
| `an_old_socket_file_is_not_the_new_daemon_being_ready` (host) | The old file stays, or is removed during the start; the new daemon then listens late, or fails. Four cases. |
| `a_daemon_that_never_listens_is_waited_for_despite_an_old_socket_file` (host) | `Ok`, and not before `startup_wait` is over. |
| `a_socket_of_another_daemon_is_not_the_new_one_being_ready` (host) | Another process listens: not ready. One from before the start is never asked, one that binds during it at most 3 times. Then the new daemon takes its place: ready. |
| `another_daemon_that_closes_at_once_is_not_asked_at_every_poll` (host) | 5 listeners in turn, each closing at once: at most 3 questions each. Then the new daemon is ready. |
| `a_start_that_fails_for_good_is_shown_despite_an_old_socket_file` (client) | `Failed` with the reason. |
| `a_start_that_fails_beside_a_running_daemon_is_not_shown` (client) | The same error passes if somebody listened at the attempt, and the next connection is a real attempt, not a question. |
| `a_start_that_fails_while_another_daemon_comes_up_is_not_shown` (client) | Nobody listened at the attempt; a daemon binds during the start. The error passes. |
| `a_daemon_that_listened_once_does_not_hide_a_failure_for_ever` (client) | It ends after the attempt, and its file stays. The second start's error is shown. |
| `a_start_that_met_an_ending_daemon_is_soon_repeated` (client, already there) | Another daemon's lock, with an old file. Before, the file alone made it pass; now the lock message does. |

**The host's daemon** is the test binary itself (`scripted_daemon`). It does what the test tells it over a socket, so "late" and "fails" are events. It exits when the test ends, without a signal. A daemon that fails at once is the "fails" case, where the test chooses the moment: without that, the old code could have passed by luck.

**Fixed waits** only show that something has *not* happened: `WATCHED` (200 ms), also in each of the 5 rounds. A slow machine makes fewer polls in that time, so it can only hide a defect there, never fail correct code.

**Why 5 rounds:** the listener must close before the system is asked for its name, and nothing can force that from outside. In any one round the name may come first, which hides the defect. That is rare: 7 of 20,000 connections in the orchestrator's measurement. On Linux the name is always there, so the test shows the unnamed case only on macOS. A small program confirmed what macOS says then: the connection has no error, and the name is refused with `ENOTCONN`.

### To see them fail
Expected from reading; I tried none of them. Undo each one before the next. Some leave unused code, which is only a warning in `cargo test`.

In `lifecycle.rs`; the last one stands for `another_daemon_that_closes_at_once_…`, "the third" for `a_socket_of_another_daemon_…`:

| Change | Fails |
|---|---|
| `if late \|\| ready.exists() {` in place of `if late \|\| listens(…) {` | All four host tests |
| `if late \|\| !ready.exists() \|\| listens(…) {` | The first one, in its "removed" cases; perhaps the third and the last too |
| `if late {` | The first ("an answer", after 60 s), the third ("nobody connected") and the last ("never asked") |
| `let mut other = None;` before the spawn | The third ("the one from before was asked") |
| `Listener::Process(_) => true` in `listens`, for any pid | The third |
| Remove `*other = file;` | The third and the last ("asked … times", with well over 3) |
| `Listener::Unnamed => false`, apart from `Process(_)` | The last, on macOS ("asked … times", with well over 3) |

In `connection.rs`:

| Change | Fails |
|---|---|
| Add `\|\| socket.exists()` | `a_start_that_fails_for_good_…` and `a_daemon_that_listened_once_…` |
| Remove `\|\| listened` | `a_start_that_fails_beside_…` ("the client is connected": it met a question) |
| Remove `\|\| within(UnixStream::connect(socket)).await.is_ok()` | `a_start_that_fails_while_…` |
| `_ => Ended::Unreachable` where connecting fails | `a_start_that_fails_for_good_…` and `a_daemon_that_listened_once_…` |
| Remove the lock message's condition | `a_start_that_met_an_ending_daemon_…` |

## Verified by the orchestrator (macOS, 2026-12-25)
- **At `174eaffd`:** format and clippy clean; `atrium-host` 136 passed, 0 failed, 11 ignored. `atrium-client`, `atrium-daemon` and `atrium-app` ran at `6da1de40`, whose code is the same but for a comment: all their tests passed.
- **The new host tests, repeated:** 20 times alone and 60 times with six runs at once, no failure.
- **The defects in the tables above:** each one was applied and made the named tests fail. After the last change of the tests, the four that depend on it were tried again: "asked 15 times" and "asked 17 times" where 3 are allowed.
- **In the first run, at `c94f4798`, two tests of `m2s1_pty.rs` failed** (`s10_close_is_verified_during_a_build` and `cr30_wait_exited_sees_the_exit_while_a_job_keeps_the_terminal_open`, both `Unverified` for `Verified`). The machine was loaded, this task doesn't touch that code, and they passed in both later runs. The cause wasn't looked for.
- **Not run on Linux here:** CI does that.

## For the verification task
```
cargo fmt --all --check
env CARGO_TARGET_DIR=/Users/pedro/.t-82 cargo clippy -p atrium-host -p atrium-client -p atrium-app --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-82 cargo test -p atrium-host --test lifecycle
env CARGO_TARGET_DIR=/Users/pedro/.t-82 cargo test -p atrium-client
env CARGO_TARGET_DIR=/Users/pedro/.t-82 cargo test -p atrium-daemon --test start_refusal
env CARGO_TARGET_DIR=/Users/pedro/.t-82 cargo test -p atrium-app --test m2s1_bridge
```
`start_refusal` runs the real `atriumd` against `spawn_detached_wait` and the client. Repeat the new tests, for example 20 times, also on a busy machine.

## Not covered, or not certain
- **Linux** was only read, not compiled. There the system names the process that called `listen`, which is `atriumd` itself. On macOS a small program confirmed that the listener is named even before it accepts.
- **No test for:** an exit in the last moment before the deadline, a full queue on Linux (`WouldBlock`), a reused inode with the same time of last change, and forgetting the remembered file once it is gone (it matters only for such an inode).
- **No test with a real full daemon.** The tests show that no question reaches a daemon that was there before.
- **A daemon that hangs with a full queue on macOS** refuses connections, so it looks like nobody. If the new daemon then fails before it gets to the lock, that is shown.
- **The real daemon with an old file and a `logs` folder open to others** (the issue's example) has no test of its own: `start_refusal.rs` belongs to `atrium-daemon`. The two halves are tested apart.
- **A daemon started through a wrapper that doesn't `exec`** (`ATRIUM_DAEMON`, debug builds) has another pid, so the hook answers at its deadline (500 ms). It still works.
- **A process that listens and always closes** keeps the client at "Connecting", also when every start fails. That was so before.
- **The log is shared.** The error is read from the last lines written since the start. If another daemon's "already running" line is among them, a real failure passes once and is shown by a later start.

## Outside the owned paths
- **`without_place` in `crates/atrium-daemon/src/server.rs`** waits up to 6 s for a place without noticing that the other side has closed. That is on `dev` already, and gets an issue of its own (orchestrator). This change no longer depends on it.
- The daemon's own error texts weren't in the way.
