# issue82-old-socket-file handoff

An old socket file no longer passes for the new daemon being ready, and a start that fails for good is shown with its reason. **No test was run** (D-123). Only `cargo fmt --all` and `cargo check --tests -p atrium-host -p atrium-client -p atrium-app` ran, on macOS, without warnings.

## What changed
**`crates/atrium-host/src/lifecycle.rs`, `spawn_detached_wait`**
- **Ready means that the new process itself listens on the socket.** The function connects, asks the system which process listens there, and compares its pid with the child's. The child isn't reaped before the function answers, so its pid can't belong to anybody else.
- So nothing depends on the file: not on its age, its inode, or who removes it and when.
- **Another daemon that listens is asked once per file**, not at every poll (10 ms). Each question takes one of its places for a moment, and a full daemon has few to spare. The file is remembered by device, inode and time of last change. If a new file ever matched all of these, the answer would come at the deadline: later, not wrong.
- **An exit before the deadline is always noticed**, also when the waiting thread runs late: the clock is now read before the process is looked at. This holds with and without a log.
- The connection is made by tokio, without blocking, in a short thread of its own. On Linux a blocking one would hang on a daemon that hangs with a full queue.

**`crates/atrium-client/src/connection.rs`, `is_transient_start_error`**
- `socket.exists()` is gone. Instead, the client tries to connect: a start error passes if somebody listens.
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
| Another daemon is running | The lock message. If the new one failed before it got to the lock: somebody listens | Passes |
| Another daemon is ending and still has the lock (#76, #78) | The lock message. The hook now sees it, where it used to answer `Ok` at once | Passes; started again after 0.75 s, as before |
| An ending daemon has let go of the lock | The new daemon gets the lock and listens | `Ok` |
| A daemon closed before it was named (#76), or was gone when checked (#79) | `Unreachable`, which runs the hook. Then one of the rows above | As above |
| A full daemon (#60) | `Unreachable`; the new one meets the lock | Passes |
| The new daemon is alive and doesn't listen by the deadline | It hasn't exited | `Ok`, as before; if it ends later, a later start says why |

**One case is shown and not passed over:** the new daemon fails for a reason of its own before it gets to the lock, while another one is starting or ending and doesn't listen.
- **Ending:** nothing would run afterwards, so the reason is right.
- **Starting:** the other daemon may still come up, and the window then shows the failure until the user tries again. On `dev` this was already so when there was no socket file. Both daemons make the same checks on the same folders, so it should be rare.
- The client can't see the lock: neither it nor `spawn_detached_wait` is given its path. Testing it would also mean taking it for a moment, and a daemon starting just then would end because of that.

## Speed
A start with an old file now goes like one without: the hook answers when the daemon listens (checked every 10 ms), and the client connects after its usual 50 ms. Before, the hook answered at once and the client met the daemon on its backoff. By reading the code, one start can be up to about 60 ms later than before, and others are earlier (a daemon ready after 160 ms: about 220 ms instead of 350).

## Tests
| Test | What it shows |
|---|---|
| `an_old_socket_file_is_not_the_new_daemon_being_ready` (host) | The old file stays, or is removed during the start; the new daemon then listens late, or fails. Four cases. |
| `a_daemon_that_never_listens_is_waited_for_despite_an_old_socket_file` (host) | `Ok`, and not before `startup_wait` is over. |
| `a_socket_of_another_daemon_is_not_the_new_one_being_ready` (host) | Another process listens: not ready, and asked once. Then the new daemon takes its place: ready. |
| `a_start_that_fails_for_good_is_shown_despite_an_old_socket_file` (client) | `Failed` with the reason. |
| `a_start_that_fails_beside_a_running_daemon_is_not_shown` (client) | The same error passes while somebody listens. |
| `a_start_that_met_an_ending_daemon_is_soon_repeated` (client, already there) | Another daemon's lock, with an old file. Before, the file alone made it pass; now the lock message does. |

**The host's daemon** is the test binary itself (`scripted_daemon`). It does what the test tells it over a socket, so "late" and "fails" are events. It exits when the test ends, without a signal. A daemon that fails at once is the "fails" case, where the test chooses the moment: without that, the old code could have passed by luck.

**`WATCHED` (200 ms)** is the one fixed wait, for showing that a call has *not* answered. A slow machine can only hide a defect there, never fail correct code.

### To see them fail
Expected from reading, not tried. Undo each one before the next.

| Change | Fails |
|---|---|
| `lifecycle.rs`: `if late \|\| ready.exists()` | All three host tests |
| `lifecycle.rs`: `if late \|\| !ready.exists() \|\| listens(…)` | The first one, in its "removed" cases |
| `lifecycle.rs`: `if late` alone | The first one ("an answer", after 60 s) and the third |
| `lifecycle.rs`: `Some(_) => true` in `listens` | The third |
| `lifecycle.rs`: remove `*other = Some(file);` | The third ("it was asked again") |
| `connection.rs`: add `\|\| socket.exists()` | `a_start_that_fails_for_good_…` |
| `connection.rs`: remove `\|\| is_listened_on(socket).await` | `a_start_that_fails_beside_…` |
| `connection.rs`: remove the lock message's condition | `a_start_that_met_an_ending_daemon_…` |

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
- **No test for:** an exit in the last moment before the deadline, a full queue on Linux (`WouldBlock`), and a reused inode with the same time of last change.
- **The real daemon with an old file and a `logs` folder open to others** (the issue's example) has no test of its own: `start_refusal.rs` belongs to `atrium-daemon`. The two halves are tested apart.
- **A daemon started through a wrapper that doesn't `exec`** (`ATRIUM_DAEMON`, debug builds) has another pid, so the hook answers at its deadline (500 ms). It still works.
- **A process that listens and always closes** keeps the client at "Connecting", also when every start fails. That was so before.
- **The log is shared.** The error is read from the last lines written since the start. If another daemon's "already running" line is among them, a real failure passes once and is shown by a later start.

## Outside the owned paths
Nothing needs a change. The daemon's own error texts weren't in the way.
