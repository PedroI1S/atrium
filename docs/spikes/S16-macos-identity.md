# S16-macos-identity: do the six macOS steps of the daemon check work?

Spike for contract `docs/contracts/m2-stage1.md` §4, S16 (issue [#7](https://github.com/PedroI1S/atrium/issues/7)). Run on 2026-12-15 on macOS 27.0.1 (26A434), Apple M4 (arm64), kernel xnu-13432.1.9, Rust 1.99.1. Code: `spikes/s16-macos-identity/`. It shows the mechanism; it doesn't implement M2S1-18.

## Verdict

**Five of the six steps work as written. Step 1 needs a change, the handshake needs a step 7, and `atriumd` needs three small rules. So M2S1-18 waits for a `contract` issue.**

The steps correctly identify *a process*. They don't show that this process is the one on the other end of the connection. macOS makes the socket's audit token when the app asks for it, for whichever process last used the daemon's end. In cases 6e and 7a to 7f the real `atriumd` passed all six steps while a different process held the connection and wrote the reply.

Step 7, described below, is the app's part. It refuses all of those but 7f. It has three checks, because reading the token again after the reply is not enough alone (7b, 7c, 7d).

The three rules for `atriumd` are all required before `MACOS_DAEMON_CHECK` becomes `true`. Two let an honest daemon pass step 7 (9b, 9d). The third, giving up the sockets it inherited, closes 7f (7g).

| Step | Verdict | Evidence |
|---|---|---|
| 1. Token from the socket | **needs a change** | 6e, 7a to 7f are accepted and shouldn't be |
| 2. `p_idversion` equals `pidversion` | works as written | 3a, 4a. The call is private: see the first question |
| 3. Security gives the path | works as written | 1a to 1e, 4b, 4c. `atriumd` must not be the bundle's main program |
| 4. Open and `fstat` | works as written | 5a, 5b, 5d |
| 5. Lowest executable region is that file | works as written | 2a, 2b, 3b, 4d; 200 of 200 starts |
| 6. Same `p_uniqueid` and `p_idversion` | works as written | 3c, 4e, 4f |

### Step 7: the ways to do it, and the one I recommend

In 7a to 7f, a process that isn't `atriumd` accepts the app's connection, gives a child a copy, and then becomes the real `atriumd` by `exec`. The child answers the app. Reading the token again after the reply shows the child, unless `atriumd` used the socket in between. A read, a `poll` or a write counts, also one that moves no byte. `atriumd` can do that without knowing: if the connection was left as its standard error, one log line is enough (7c). With the socket full, that log line fails and adds no byte, and the token still names `atriumd` (7d).

In every row of this table, nothing may wait on the socket before `Hello`; that part alone closes 7b. Every row also needs `atriumd` to keep the first two rules, or an honest daemon is refused.

| Way | 6e, 7a, 7b | 7c, 7d: standard error | Standard error before `main` | 7f: `/dev/fd` | What changes |
|---|---|---|---|---|---|
| Token after the reply, alone | closed | **open** | **open** | **open** | the app |
| Token, and `atriumd` gives up inherited sockets first in `main` | closed | closed (7e) | **open** | closed (7g) | the app and `atriumd` |
| Token, and the app checks `atriumd`'s standard streams | closed | closed | closed | **open** | the app |
| **All three: token, the app's check, and `atriumd` gives up inherited sockets** | closed | closed | closed | closed (7g) | the app and `atriumd` |
| A proof from `atriumd` in the handshake | not built | not built | not built | not built | the protocol; see below |

**I recommend the fourth: both halves are required.** Neither replaces the other. The app's check doesn't see a connection on another descriptor, and `atriumd`'s rule comes too late for output before `main`. Together they close every case measured here; "What stays open" names the rest.

- **Output before `main` is real.** The Objective-C runtime wrote about 4.5 KB to standard error before `main` with `OBJC_HELP=1`, also in a program signed with the hardened runtime. `DYLD_PRINT_LIBRARIES=1` did it only without the hardened runtime. A process can be paused between `exec` and `main`, so `atriumd`'s own start-up comes too late to rule this out. I measured the output, not a whole attack with a pause, so that column is a conclusion and not a case.
- **A proof from `atriumd`** would be a fresh random value in `Hello` that only `atriumd` can answer. An echo proves nothing, since the process holding the connection reads it too. `atriumd` would have to answer over a second channel where macOS names the sender of each message, and the answer would have to be tied to this very connection, or another process could pass the value on. That is a protocol change and a new mechanism to verify. I don't recommend it for stage 1.

### Replacement text for the contract

**1. Step 1** (line 818) becomes:

> 1. read the audit token from the socket (`LOCAL_PEERTOKEN`) and keep it; the uid, `pid` and `pidversion` come from this copy. The kernel makes the token when it is asked, for the process that last used the daemon's end, so the token alone doesn't show who holds the connection: step 7, around the handshake, does;

**2. Step 7** runs around the handshake, so it goes after "Then the handshake" (line 830), not in the list of steps 1 to 6:

> **macOS, step 7: the handshake must come from the verified process.**
> - *Before `Hello`, first:* the app looks at the socket without taking anything out (`MSG_PEEK | MSG_DONTWAIT`). If nothing waits and the peer closed, the daemon is unreachable: this says nothing about its identity, and the app may try again. If bytes wait, the daemon isn't verified.
> - *Before `Hello`, second, and only when nothing waits:* none of the verified process's descriptors 0, 1 and 2 may be the daemon's end of this connection (`proc_pidfdinfo(PROC_PIDFDSOCKETINFO)`: its `soi_so` against the `unsi_conn_so` of the app's own end). `EBADF` and `ENOTSOCK` mean that the descriptor isn't it; any other error is a failure. If the app's end no longer has a peer, the daemon is unreachable.
> - *After `Welcome` or `Incompatible` is read whole,* and before anything in it is used or shown, `LOCAL_PEERTOKEN` is read again, and the whole token must equal step 1's. Any other token and any error, `ENOTCONN` included, is a failure.
>
> On a failure nothing in the frame is acted on or shown. The window uses only its own text, with the path and the pid from steps 1 to 6.

The order of the first two matters. When a peer wrote something and closed, the bytes must decide. The second check alone would call that peer unreachable instead of refusing it (9b).

**3. The `VerifiedDaemon` API** (lines 329 to 335) needs a way to run it, because the pin is private to `atrium_host`:

> ```rust
> #[cfg(target_os = "macos")]
> impl VerifiedDaemon {
>     pub fn before_hello(&self, stream: &tokio::net::UnixStream) -> Result<BeforeHello, PeerError>;   // step 7, before `Hello`; nothing was read from `stream` yet
>     pub fn after_reply(&self, stream: &tokio::net::UnixStream) -> Result<(), PeerError>;             // step 7, once the first frame is read whole, before any use of it
> }
> #[cfg(target_os = "macos")]
> pub enum BeforeHello { Ready, Closed }   // Closed: unreachable, not a failed check
> ```

All of it is macOS only, the enum included. This spike says nothing about Linux, and nothing changes there.

**4. In the paragraph that starts "The steps that take a bare pid (2, 5, 6)"** (line 827), add after its first sentence:

> Step 7 ties that generation to the connection: the last process to use the daemon's end must still be the verified one after its reply, and it must not have the connection as a standard stream, where it could use it without meaning to. The check of the standard streams needs no bracket of its own: an equal token at the end shows that the same generation was there all along.

**5. M2S1-18** (line 1138): "steps 1–6" becomes "steps 1–7".

**6. Three rules for `atriumd`,** all required. They are outside M2S1-18's files, so somebody has to own them, and they must be in before `MACOS_DAEMON_CHECK` becomes `true`. They go after step 7:

> **What `atriumd` does for step 7:**
> 1. It sends nothing before it has read `Hello`. That includes a refusal because it is full.
> 2. After `Incompatible` it closes only its sending half, and keeps the connection until the app closes it, for a few seconds at most.
> 3. On macOS, before anything else in `main`, each of the descriptors 0, 1 and 2 that is a socket or is closed becomes `/dev/null`, and every other inherited socket is closed.

- **Without rule 1** an honest full daemon fails step 7 (9b).
- **Without rule 2** the token is gone before the app can read it (9c, 9d).
- **Without rule 3** 7f is open. It is for macOS only: elsewhere a service manager may give a service a socket as its standard output on purpose.
- **Why rule 3 names closed streams:** if one stayed closed, the next connection could get its number, and step 7 would refuse an honest daemon. Rust's own start-up already opened closed streams on `/dev/null` here, before `main`. The rule says it so that nothing depends on that.

**7. S16's Test** (lines 852 to 864). The macOS rows go after line 860. For M2S1-18:

> - macOS, a connection held by another process while the token names a real `atriumd` is refused: after the first process became `atriumd` by `exec`; when the reply was sent before `Hello`; and when the connection is `atriumd`'s standard error and `atriumd` writes to it after the reply;
> - macOS, a peer that closes before `Hello` is unreachable, not refused; an `Incompatible` followed by a half-close is accepted, and one followed by a close is refused with nothing of it shown;

For whoever owns the rules for `atriumd`, with the real program:

> - `atriumd` sends nothing before `Hello`, also when it is full: a client that only connects reads no byte; once it sends `Hello`, it gets the refusal;
> - after `Incompatible` the client reads the end of the stream while the connection still exists (on macOS `LOCAL_PEERTOKEN` still answers); `atriumd` lets go when the client closes, and after its limit when the client doesn't;
> - macOS, `atriumd` started with a socket as descriptor 2 and another as descriptor 20, and with descriptors 0 and 1 closed, has `/dev/null` as 0, 1 and 2, and 20 is closed, before it does anything else;

None of these rows needs pid reuse: an `exec` keeps the pid and changes `pidversion`, which is the same state a reused pid leaves. They are deterministic and can run in CI. All are fast, except the one that waits for `atriumd`'s limit. **The real pid reuse doesn't belong in CI:** it took 95 s in this run, and up to 183 s in others, depending on how far the pid counter is. It belongs in `m2s1_daemon_peer_hostile_macos.rs` as an ignored test that somebody starts by hand, as do the Test's existing macOS rows that need a reused pid.

**8. `own_install()`** (declared at line 337, used at lines 811 to 813; the text goes after line 813). This is a clarification for macOS only; Linux keeps what it has. S16 doesn't say how it spells the app's folder. It must use the kernel's spelling, or a good daemon is refused. Proposed text:

> On macOS, `own_install()` uses the path that `proc_pidpath` gives for the app's own pid, read once when the app starts and kept. It isn't `realpath`'s or the path the app was started with. If the call fails, for example because the app's file was already deleted, `own_install()` fails, and the app says that it can't verify its daemon and must be started again.

`proc_pidpath` names the program that runs and opens nothing. It gave the kernel's spelling also for a start through `/System/Volumes/Data/…`, where `realpath` doesn't (1i). After a replacement by rename it still gave the path; after a deletion it failed with `ENOENT`. `F_GETPATH` on `current_exe()` gave the same answers here, but it opens whatever is at the path by then.

### What stays open

- **`/dev/fd` (7f), for an `atriumd` without rule 3.** The connection is another descriptor, say 20, and `atriumd` is led to use a file that is really `/dev/fd/20`. Whoever starts `atriumd` chooses its arguments and environment, so any path it takes from there could be that one. A read, a `poll` or a write was enough. The read and the `poll` moved no byte and left no trace. Only opening the file, or `select`, wasn't enough. With rule 3 the name leads nowhere (`EBADF`, 7g).
- **The same before `main`, without the hardened runtime.** There `dyld` can be told to write to a named file before rule 3 can run (`DYLD_PRINT_TO_FILE`). With the hardened runtime it didn't. I measured this with an ordinary file, not as a whole attack.
- **Code put into `atriumd` itself.** Without the hardened runtime, a same-user process can start the real program with its own library in it. Then it is the verified process, and no check from outside sees a difference. I didn't run this. The hardened runtime is meant to stop it, and 1e shows that S16 accepts such a program, signed ad hoc.
- **Step 7 is about the first reply.** A later message from another process needs a copy of the connection from the real `atriumd`. `atriumd` must keep its connections out of the programs it starts.
- **Blocking the app.** A same-user process that sits on the socket can always keep the app from its daemon. With step 7 the app then says that it couldn't verify it.
- S16's stated limit stays: it doesn't protect against a same-user process that rewrites files inside the root.

**Why `ENOTCONN` can't be accepted after `Incompatible`.** A false refusal followed by a close looks exactly like an honest one (9d, 9e). The harm is more than a needless `replace`: its protocol version, message, daemon version and number of running turns would reach the window. With protocol 2 the app sends nothing, stays blocked, and asks the user to quit a daemon, in words the other process partly chose. So the frame counts only if the token can still be read. An older daemon that closes at once is then not verified, and the app can't replace it through `replace`: the user has to quit it. That is why rule 2 must be in before the check is switched on. The window can still name such a daemon, because the pid and path come from steps 1 to 6.

## Run it

The same line works in fish, bash and zsh, from the repository root:

```fish
./spikes/s16-macos-identity/run.sh
```

It takes between about 100 and 200 seconds, nearly all of it for the reused pid. It exits non-zero if any observed result differs from the expected one, including a gap that closes. `--no-reuse` skips the reused pid for a quick look and always exits non-zero, because not every case ran.

The last full run: 66 rows and 67 facts, 10 gaps, 0 unexpected, exit 0.

## Cases

"Shape" is the contract's rule that the path is the install's `atriumd`. It runs between steps 3 and 4. A **gap** is a case that is accepted and shouldn't be: by the six steps, or where the table says so by a part of step 7.

| Case | Expected | Observed | Decided by |
|---|---|---|---|
| **1. Sibling daemon** | | | |
| 1a development layout | accepted | accepted | all six |
| 1b same, checked before the daemon calls `accept` | accepted | accepted | all six |
| 1c stable layout | accepted | accepted | all six |
| 1d stable layout, bundle signed ad hoc | accepted | accepted | all six |
| 1e hardened runtime, signed ad hoc | accepted | accepted | all six |
| 1f to 1j started through `/tmp`, `/var`, a linked folder, `/System/Volumes/Data`, another letter case | accepted | accepted | all six |
| 1k the file has a second hard link | accepted | accepted | all six |
| 1l same, after the other name was used | recorded | refused | shape |
| **2. Replaced binary** | | | |
| 2a by rename, before the check | refused at 5 | refused | 5, another file number |
| 2b by rename, between 3 and 4 | refused at 5 | refused | 5, another file number |
| 2c by rename, after 4 | accepted | accepted | the file opened in 4 is the one that runs |
| 2d deleted | refused | refused | 3, the path is gone |
| 2e overwritten in place with another build | recorded | accepted | none |
| 2f overwritten in place with no program | recorded | refused | 3, Security can't read it |
| **3. Reused pid (real)** | | | |
| 3a between 1 and 2, by the same program | refused | refused | 2 |
| 3b between 3 and 5, by another program | refused | refused | 5, another path |
| 3c between 3 and 5, by the same program | refused | refused | 6, another `p_uniqueid` |
| **4. Same pid, new program** | | | |
| 4a `exec` between 1 and 2 | refused | refused | 2 |
| 4b, 4c `exec` between 2 and 3, of another program and of the same file | refused | refused | 3 |
| 4d `exec` of another program between 4 and 5 | refused | refused | 5 |
| 4e `exec` of the same file between 4 and 5 | refused | refused | 6, another `p_idversion` |
| 4f `exec` of another program between 5 and 6 | refused | refused | 6 |
| **5. Wrong file facts** | | | |
| 5a group-writable, 5b world-writable | refused at 4 | refused | 4 |
| 5c started through a symlink at the path | refused | refused | shape: the kernel names the real file |
| 5d a symlink put at the path between 3 and 4 | refused at 4 | refused | 4, `ELOOP` |
| foreign-owned | refused at 4 | **not run** | needs root |
| **6. Peer gone before step 1, its child holds the socket** | | | |
| 6a not reaped yet | refused | refused | 1, `EINVAL` |
| 6b reaped, pid not reused | refused | refused | 1, `EINVAL` |
| 6d pid reused by another program | refused | refused | shape: the token names the new process |
| 6e a stranger's pid reused by a real `atriumd` | refused | **accepted: gap** | step 7 refuses it: the token names the child |
| **7. Another process holds the connection** | | | |
| 7a a stranger accepts, forks a child, then becomes the real `atriumd` by `exec` | refused | **accepted: gap** | step 7 refuses: the token names the child |
| 7b same, and the reply was sent before the `exec` | refused | **accepted: gap** | step 7 refuses: bytes wait before `Hello` |
| 7c same as 7a, the connection is `atriumd`'s standard error, and it logs a line after the child's reply | refused | **accepted: gap** | **the token alone accepts it too**; step 7 refuses: descriptor 2 |
| 7d same, with the socket full: the log line fails with `EAGAIN` and adds no byte | refused | **accepted: gap** | **the token alone accepts it too**; step 7 refuses: descriptor 2 |
| 7e same as 7c, but `atriumd` gives up inherited sockets in `main` | refused | **accepted: gap** | step 7 refuses: the token names the child |
| 7f the connection is descriptor 20, and `atriumd` writes to, reads from or polls `/dev/fd/20` | refused | **accepted: gap**, each of the three | **step 7 accepts it** |
| 7f same, but `atriumd` only opens it, or uses `select` | refused | refused by step 7 | the token names the child |
| 7g same as 7f, with a write, a read, a `poll` or `select`, but `atriumd` gives up inherited sockets in `main` | refused | refused by step 7 | the token names the child |
| **8. Other mappings** | | | |
| 8a the daemon mapped 200 more executable file regions | accepted | accepted | all six |
| **9. A peer that closes or refuses, with step 7** | | | |
| 1a and 1b, the honest daemon | accepted | accepted | the token is unchanged |
| 9a an honest daemon closes before `Hello` | disconnected | disconnected | the socket is at its end |
| 9b an honest daemon refuses before `Hello` and closes | recorded | refused | bytes wait before `Hello`; the standard-stream check alone says "disconnected" |
| 9c an honest daemon reads `Hello`, refuses, closes its sending half | accepted | accepted | the token is unchanged |
| 9d same, but it closes at once | recorded | refused | `ENOTCONN` |
| 9e a stranger's child forges a refusal, then closes | refused | refused | `ENOTCONN` |

**The pid reuse was real.** Children were started and reaped one at a time, and all 5 wanted pids came round after 99,088 starts in 95 seconds. The limits were 300,000 starts or 15 minutes.

**In-place overwrite (2e).** The file number stays, so step 5 can't see it. The running daemon kept answering, and a new start from that file was killed by macOS (signal 9). `SecCodeCheckValidity` notices it (-67034, the code on disk changed). I don't propose adding that call: the stable install never replaces in place, and S16 already excludes same-user rewriting. Rebuilding the spike with Cargo gave its program a new file number, so a rebuild is a replacement, not an overwrite.

**Hard links (1l).** The kernel keeps one name per file, the one last looked up. If `atriumd` has a second name, a good daemon can be refused. That fails safely. Cargo didn't make hard links for the spike's programs here (link count 1). M2S1-18 and `install-stable` should keep it that way.

A whole check of six steps takes about 0.2 ms.

## Answers

### Is `PROC_PIDUNIQIDENTIFIERINFO` public?

**No.** The macOS 27.0 SDK has neither the number nor the struct. They are in Apple's published kernel source, in `bsd/sys/proc_info_private.h`:

| | Number | Struct | Size |
|---|---|---|---|
| xnu-10002.61.3 (macOS 14.2) | 17, line 134 | line 44 | 56 bytes |
| xnu-12377.121.6 (newest tag published) | 17, line 150 | line 45, with a static assertion on 56 | 56 bytes |
| macOS 27.0.1, run time | 17 answers | fields match, as below | 56 bytes |

```c
uint8_t  p_uuid[16];
uint64_t p_uniqueid;
uint64_t p_puniqueid;
int32_t  p_idversion;
int32_t  p_orig_ppidversion;
uint64_t p_reserve2;
uint64_t p_reserve3;
```

That is xnu-12377.121.6. In 14.2 the fields after `p_idversion` are `uint32_t p_reserve2; uint64_t p_reserve3; uint64_t p_reserve4;`, at the same places.

At run time the spike offers a larger buffer and refuses any answer that isn't exactly 56 bytes. It also checked the fields: `p_idversion` equals the token's `pidversion`, `p_puniqueid` is the parent's `p_uniqueid`, and an `exec` changes `p_idversion` but not `p_uniqueid`.

**The risk:** Apple may change or restrict it without notice. A changed size or an error refuses the daemon, which is safe but stops the app from connecting. Fields that move without a size change would most likely fail the comparison in step 2.

**Which versions:** I can speak for 27.0.1 from running it. For 14.2 and xnu-12377.121.6 I only read the source, and nothing ran there. The kernel source of macOS 27 isn't published. Versions in between weren't looked at.

**An alternative is in the SDK.** `proc_pidpath_audittoken` (`<libproc.h>`, macOS 11+) gives the program's path and answers `ESRCH` when the pid no longer has the token's `pidversion`; after an `exec` it did. Calling it at steps 2 and 6 could replace the private call. That header also says its calls may change, and steps 5 and 7 use others from it, but a program can at least be built against it. The steps work as written, so this is a choice for the contract's owner, not a required change.

### When is the socket's audit token taken?

**When the app asks**, not when the peer connects. In `bsd/kern/uipc_usrreq.c` (line 902 in xnu-12377.121.6, line 876 in 14.2) `LOCAL_PEERTOKEN` looks up the pid that last used the peer's end and builds the token from the process that has that pid at that moment. Measured:

- before `accept`, it names the process that listened;
- after a child accepts, reads or writes, it names the child;
- a child that only holds a copy doesn't change it;
- a write that fails because the socket is full changes it too (7d). So do a read that finds nothing and a `poll`; opening the socket through `/dev/fd` and `select` don't (7f). In the source, the listen, accept, connect, send, receive, `poll` and `kevent` paths note the process first (`so_update_last_owner_locked` in `bsd/kern/uipc_socket.c`; for a send, line 2097 in xnu-12377.121.6 and line 2234 in 14.2, before the check for room);
- it can still be read after the peer closed only its sending half (9c);
- after an `exec`, the same connection gives a token with a new `pidversion`;
- once the peer's process is gone, it is `EINVAL`; once the peer closed its end, `ENOTCONN`.

**Yes, this leaves a gap**, and it lies before step 2. If the pid was reused before the app asked, the token describes the new process, and steps 2 to 6 then agree with each other about the wrong one. The path's shape catches another program (6d) but not a real `atriumd` (6e). Step 7 closes it, with the rules for `atriumd` and within the limits under "What stays open".

Step 7 needs one more call, `proc_pidfdinfo`. Its header (`<libproc.h>`) is in the SDK, and says that the calls in it may change. It gives the kernel's name for a socket and for the one it is connected to. The kernel source shows the names scrambled but still comparable (`bsd/kern/socket_info.c`, lines 76 and 182 in xnu-12377.121.6, lines 74 and 180 in 14.2), and comparing them worked on 27.0.1.

### What does `SecCodeCopyPath` return inside `Atrium.app`?

**The program's path**, as step 4 needs, when `Info.plist` names `atrium` as the main program, and also when it names none. If `Info.plist` named `atriumd`, it would return the bundle's path, and the daemon would be refused. S17 puts both programs in the bundle; `CFBundleExecutable` must stay `atrium`.

`proc_pidpath_audittoken` gave the program's path in all three layouts, through the same audit token.

### Do paths and file numbers in step 5 match step 4's?

**Yes**, through `/tmp`, `/var`, a linked folder, `/System/Volumes/Data` and another letter case. Security and the region walk both report the kernel's resolved path, and device and inode agree. They also match for a program signed only by the linker, signed ad hoc, signed ad hoc with the hardened runtime, and inside a bundle signed ad hoc. The exception is a second hard link (1l).

### Is the lowest file-backed executable region always the main program?

**Yes in everything measured:** 200 of 200 starts, and `/bin/cat` both natively and as an Intel program under Rosetta. In those 200 starts it was the only such region; `dyld` and the system libraries didn't show up as file-backed regions.

There is also a reason. The kernel extends the unusable area at address 0 up to the main program's start (`bsd/kern/mach_loader.c`, line 2569 in xnu-12377.121.6, line 2234 in 14.2). The kernel placed none of 200 later mappings below the main program, and an explicit request 16 KiB or 1 MiB below it failed with `ENOMEM`. Newer source has an exception for some Intel programs, where only the first page is fixed; the rest is reserved another way. Atrium's programs are arm64 on this Mac.

## Not tested

- A foreign-owned `atriumd`: it needs root.
- Any other macOS version, an Intel Mac, or an Intel build of the spike.
- A program signed with a Developer ID or notarized: no credential was used.
- The real `atriumd` and app, and the real handshake. The peer is a stand-in, and its replies are plain words, not the protocol.
- S16's rule on the folders above the program. It isn't one of the six steps.
- `exec` or pid reuse in the middle of a single system call. The pauses are between steps.
- A process paused between `exec` and `main`, and a library put into `atriumd`.
- The three rules in the real `atriumd`, and whether it can be led to a `/dev/fd` path. `kevent` as a use of the socket is from the source only.

## How the spike stays safe

Everything ran in new temp folders that the runner removes. It sends no signal by pid: peers stop when their control connection closes, and only the runner's own handle may kill one. No `sudo`, system setting or credential was used. The only dependency is `libc`.
