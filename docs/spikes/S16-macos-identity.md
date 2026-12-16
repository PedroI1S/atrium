# S16-macos-identity: do the six macOS steps of the daemon check work?

Spike for contract `docs/contracts/m2-stage1.md` §4, S16 (issue [#7](https://github.com/PedroI1S/atrium/issues/7)). Run on 2026-12-15 on macOS 27.0.1 (26A434), Apple M4 (arm64), kernel xnu-13432.1.9, Rust 1.99.1. Code: `spikes/s16-macos-identity/`. It shows the mechanism; it doesn't implement M2S1-18.

## Verdict

**Five of the six steps work as written. Step 1 needs a change, so M2S1-18 waits for a `contract` issue.**

The steps correctly identify *a process*. They don't show that this process is the one on the other end of the connection. macOS makes the socket's audit token when the app asks for it, for whichever process last used the daemon's end. In three cases the real `atriumd` passed all six steps while a different process held the connection and wrote the reply. A seventh step, described below, refused all three and accepted the honest daemon.

| Step | Verdict | Evidence |
|---|---|---|
| 1. Token from the socket | **needs a change** | 6e, 7a and 7b are accepted and shouldn't be |
| 2. `p_idversion` equals `pidversion` | works as written | 3a, 4a. The call is private: see the first question |
| 3. Security gives the path | works as written | 1a to 1e, 4b, 4c. `atriumd` must not be the bundle's main program |
| 4. Open and `fstat` | works as written | 5a, 5b, 5d |
| 5. Lowest executable region is that file | works as written | 2a, 2b, 3b, 4d; 200 of 200 starts |
| 6. Same `p_uniqueid` and `p_idversion` | works as written | 3c, 4e, 4f |

### Replacement text for the contract

Step 1 becomes:

> 1. read the audit token from the socket (`LOCAL_PEERTOKEN`) and keep it; the uid, `pid` and `pidversion` come from this copy. The kernel makes the token when it is asked, for the process that last used the daemon's end, so the token alone doesn't show who holds the connection: step 7 does;

Add after step 6:

> 7. the handshake must come from that same process. After step 6 and before `Hello` is sent, nothing may be waiting to be read on the socket. After `Welcome` is read whole, and before anything in it is acted on, `LOCAL_PEERTOKEN` is read again and the whole token must equal step 1's. The daemon closes right after `Incompatible`, so there, and only there, `ENOTCONN` is accepted instead of a token; any other token or error is refused.

Replace "The steps that take a bare pid (2, 5, 6) are bracketed by 2 and 6, so they are tied to the audit token's process generation." with:

> The steps that take a bare pid (2, 5, 6) are bracketed by 2 and 6, so they are tied to the audit token's process generation. Step 7 ties that generation to the connection: sending makes the sender the socket's last user.

Add to S16's **Test**, for M2S1-18:

> - macOS: a connection held by another process, while the token names a real `atriumd`, is refused: after the first process exited and its pid was reused, after it became `atriumd` by `exec`, and when the reply was sent before `Hello`;

**A smaller clarification, not one of the steps.** S16 doesn't say how `own_install()` spells the app's own folder. It must use the kernel's spelling, or a good daemon is refused. Proposed text:

> `own_install()` takes the app's own path from `F_GETPATH` on its opened executable, not from `realpath` or the path it was started with.

`realpath` was enough for `/tmp`, `/var`, a linked folder and another letter case, but not for a start through `/System/Volumes/Data/…` (1i). `F_GETPATH` was right in all five.

### What step 7 doesn't do

- It proves who sent the first reply, not every later message. A later sender would need a copy of the connection from the real `atriumd`.
- `Incompatible` stays weaker, because the token is gone once the daemon closes. A false one makes the app open a new connection, verify it again and send `replace`, so the worst result is that the real daemon is asked to stop.
- S16's stated limit stays: it doesn't protect against a same-user process that rewrites files inside the root.

## Run it

The same line works in fish, bash and zsh, from the repository root:

```fish
./spikes/s16-macos-identity/run.sh
```

It takes about 100 seconds, nearly all of it for the reused pid. It exits non-zero if any observed result differs from the expected one, including a gap that closes. `--no-reuse` skips the reused pid for a quick look and always exits non-zero, because not every case ran.

The last full run: 43 rows and 40 facts, 0 unexpected, exit 0.

## Cases

"Shape" is the contract's rule that the path is the install's `atriumd`. It runs between steps 3 and 4. A **gap** is a case the six steps accept and shouldn't.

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
| 6e pid reused by a real `atriumd` | refused | **accepted: gap** | step 7 refuses it |
| **7. Another process holds the connection** | | | |
| 7a a process accepts, forks a child, then becomes the real `atriumd` by `exec` | refused | **accepted: gap** | step 7 refuses the child's reply |
| 7b same, and the reply was sent before the `exec` | refused | **accepted: gap** | step 7 refuses: bytes wait before `Hello` |
| 1a and 1b with step 7 | accepted | accepted | the token is unchanged |
| **8. Other mappings** | | | |
| 8a the daemon mapped 200 more executable file regions | accepted | accepted | all six |

**The pid reuse was real.** Children were started and reaped one at a time, and all 5 wanted pids came round after 98,774 starts in 95 seconds. The limits were 300,000 starts or 15 minutes.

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
int32_t  p_orig_ppidversion;  /* reserved in 14.2 */
uint64_t reserved[2];
```

At run time the spike offers a larger buffer and refuses any answer that isn't exactly 56 bytes. It also checked the fields: `p_idversion` equals the token's `pidversion`, `p_puniqueid` is the parent's `p_uniqueid`, and an `exec` changes `p_idversion` but not `p_uniqueid`.

**The risk:** Apple may change or restrict it without notice. A changed size or an error refuses the daemon, which is safe but stops the app from connecting. Fields that move without a size change would most likely fail the comparison in step 2.

**Which versions:** I can speak for 27.0.1 from running it. For 14.2 and xnu-12377.121.6 I only read the source, and nothing ran there. The kernel source of macOS 27 isn't published. Versions in between weren't looked at.

**A public alternative exists.** `proc_pidpath_audittoken` (`<libproc.h>`, macOS 11+) gives the program's path and answers `ESRCH` when the pid no longer has the token's `pidversion`; after an `exec` it did. Calling it at steps 2 and 6 could replace the private call. The steps work as written, so this is a choice for the contract's owner, not a required change.

### When is the socket's audit token taken?

**When the app asks**, not when the peer connects. In `bsd/kern/uipc_usrreq.c` (line 902 in xnu-12377.121.6, line 876 in 14.2) `LOCAL_PEERTOKEN` looks up the pid that last used the peer's end and builds the token from the process that has that pid at that moment. Measured:

- before `accept`, it names the process that listened;
- after a child accepts, reads or writes, it names the child;
- a child that only holds a copy doesn't change it;
- after an `exec`, the same connection gives a token with a new `pidversion`;
- once the peer's process is gone, it is `EINVAL`; once the peer closed its end, `ENOTCONN`.

**Yes, this leaves a gap**, and it lies before step 2. If the pid was reused before the app asked, the token describes the new process, and steps 2 to 6 then agree with each other about the wrong one. The path's shape catches another program (6d) but not a real `atriumd` (6e). Step 7 closes the gap.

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
- The real `atriumd` and app. The peer is a stand-in, and "Welcome" is a plain text, not the protocol.
- S16's rule on the folders above the program. It isn't one of the six steps.
- `exec` or pid reuse in the middle of a single system call. The pauses are between steps.
- Step 7 with `Incompatible`, beyond measuring that a closed peer gives `ENOTCONN`.

## How the spike stays safe

Everything ran in new temp folders that the runner removes. It sends no signal by pid: peers stop when their control connection closes, and only the runner's own handle may kill one. No `sudo`, system setting or credential was used. The only dependency is `libc`.
