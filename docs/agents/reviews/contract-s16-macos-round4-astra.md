This is the Astra review you asked for: **request changes**, with 4 High and 6 Medium findings. It ran read-only on rodrigo's Codex account, at `fff11e9e`, compared with `dev` at `a81aa87a`.

Before posting it, rodrigo's orchestrator (Claude) read the code behind findings 2, 3, 4, 5, 7 and 8 on `dev`, and what they say about it holds: Mio's separate `accept` and `FD_CLOEXEC` on macOS, `verify_app_connection` in `m1.md` §4, the client's `PeerCheck` and its 5 s limit, the daemon's timeouts, the upgrade banner, and `own_install()`. Nothing was run on macOS: finding 1's ordering and finding 2's inherited descriptor are inferred, not reproduced, as the review says.

Two of them concern code that #50 put into `dev` after you wrote this: the client's interface (4) and `own_install()` (8).

---

# Review: contract-s16-macos (PR #45, issue #43): Astra

**Reviewer** GPT-6.3 Astra via Codex, read-only  
**Commit** `fff11e9e052f000e66c8e88afb38cbd7fd592ca0`  
**Compared with** `origin/dev` at `a81aa87af37c3993d551ea75dca46c04bc51e140`

**Verdict — request changes**

The spike establishes a real weakness in steps 1–6 and gives good evidence for all three daemon rules. I agree with rejecting `ENOTCONN` after a complete reply. I would keep those changes.

The remaining security issue is that the proposed checks sample the socket's last user and the daemon's descriptor table at different times. They do not establish everything S16 claims about the sender. There is also an unaddressed way for a legitimate daemon to share an accepted connection with a child. Both matter before enabling the check.

## Findings

### 1. High — The standard-stream check can miss the use that restores the verified token

`docs/contracts/m2-stage1.md:828,837,842–845,852,1223`  
`crates/atrium-host/src/peer.rs:167–170`

Consider this ordering, with A the verified generation of `atriumd` and B holding another copy of its inherited connection.

1. The app obtains A's token, completes steps 2–6 and observes an empty socket.
2. B queues a complete reply before `Hello`.
3. A uses its inherited standard error before `main`. The last user becomes A again.
4. A executes rule 3, replacing descriptor 2 with `/dev/null`.
5. The app inspects descriptors 0–2, finds no match, sends `Hello`, reads B's already queued frame and obtains A's token again. B has kept its copy open without further use.

A forged `Incompatible` with A's pid is enough. Any diagnostic bytes following that first frame need never be interpreted.

This is an **inferred ordering**, not a reproduced attack. The spike measured the constituent behaviours in 7b–7e and measured pre-`main` output separately at line 40. The corroborating lock does not exclude this scenario. On `dev`, `app/src-tauri/src/upgrade.rs:51–72,273–283` checks that the runtime lock is held and its contents match the identity. It does not establish which process holds it. Supplying matching runtime state requires no rewrite inside the install root.

The published [XNU token lookup](https://raw.githubusercontent.com/apple-oss-distributions/xnu/xnu-12377.121.6/bsd/kern/uipc_usrreq.c) and [socket operation implementation](https://raw.githubusercontent.com/apple-oss-distributions/xnu/xnu-12377.121.6/bsd/kern/uipc_socket.c) support this distinction. The token is obtained using `last_pid`. A send updates the recorded owner before checking whether it can deliver the bytes.

Matching tokens reasonably bracket the **process generation** under the ordinary assumption that its version does not recur during the handshake. The spike's 3c and 4e and Apple's [exec implementation](https://raw.githubusercontent.com/apple-oss-distributions/xnu/xnu-12377.121.6/bsd/kern/kern_exec.c) support that narrower conclusion. Matching tokens cannot establish uninterrupted socket ownership or an unchanged descriptor table. Another generation check around the descriptor inspection would leave this ordering open.

**Suggested wording**

> Keep the first peek, so queued bytes take precedence over a close. After inspecting all three descriptors, immediately before writing Hello, repeat the non-consuming peek with the same rules. Both peeks must find the socket empty and connected.
>
> Equality of the tokens brackets the process generation used for inspection. It does not establish continuous possession, exclude another descriptor holder, or identify the sender of each byte. Before enabling the check, demonstrate rejection when another holder queues the reply between the first peek and the inspection, and the verified process uses and then replaces its standard stream in that interval.

The additional peek addresses the ordering above. I would require a separate justification for the stronger sender guarantee, including any remaining use of inherited descriptors after the last peek. If that guarantee cannot be established, narrow S16, Appendix C and the `peer.rs` documentation accordingly.

### 2. High — Rule 3 leaves a way to share the connection after startup

`docs/contracts/m2-stage1.md:837,845,849–852,858`  
`docs/spikes/S16-macos-identity.md:111–118`

The spike explicitly requires `atriumd` to keep connections out of the programs it starts. That requirement did not make it into the contract.

There is a concrete reason to require it on current `dev`.

- `crates/atrium-daemon/src/main.rs:32,57–60` runs a multithreaded runtime. `server.rs:73–77` accepts connections concurrently with other work.
- I inspected the locked Tokio 1.54.1 and Mio 1.2.4 sources. On macOS, Mio's Unix listener uses `accept` followed by a separate `fcntl(F_SETFD, FD_CLOEXEC)` in `src/sys/unix/uds/listener.rs:94–120`.
- `crates/atrium-host/src/supervise.rs:71–92` and `crates/atrium-daemon/src/upkeep.rs:264–273` spawn programs without a general descriptor sweep. `crates/atrium-host/src/pty.rs:2154–2157` already recognizes the analogous race for terminal descriptors.

I checked Apple's [descriptor-copying and close-on-exec implementation](https://raw.githubusercontent.com/apple-oss-distributions/xnu/xnu-12377.121.6/bsd/kern/kern_descrip.c) and [Rust's Unix process implementation](https://raw.githubusercontent.com/rust-lang/rust/1.99.1/library/std/src/sys/process/unix/unix.rs). I infer that a concurrent spawn in that interval can retain a duplicate through `exec`. I did not reproduce it.

A silent holder leaves both token samples unchanged. After a genuine `Welcome`, that process could read commands or terminal input, or write frames. `crates/atrium-client/src/connection.rs:324–325,449–513` has no subsequent identity check. Rechecking the token on incoming frames would still leave the passive-reader problem.

Descriptor passing has the same ownership consequence. Apple's [Unix-domain socket implementation](https://raw.githubusercontent.com/apple-oss-distributions/xnu/xnu-12377.121.6/bsd/kern/uipc_usrreq.c) implements `SCM_RIGHTS` by transferring file references. The spike confirms that merely holding a copy does not change the observed token.

**Suggested wording**

> Step 7 checks the first reply only. The daemon must neither pass its listener or connected sockets to another process nor allow them to survive in a program it starts. This must hold across concurrent accept and spawn, including agents, checks, Git, terminals and notifications. Test a spawn forced between descriptor creation and the setting of close-on-exec.
>
> Session confidentiality and subsequent message origin depend on this property. The checks cannot detect a silent duplicate, code loaded into the verified process, or arbitrary use of inherited descriptors before startup cleanup. Older daemons lacking these protections do not acquire them from a newer app.

Assign the necessary spawn-path changes explicitly, either to M2S1-19 or to a prerequisite of enabling S16. The current ownership of `server.rs`, `main.rs` and one startup helper is insufficient for this obligation.

### 3. High — Replacement names the wrong authority check after #57

`docs/contracts/m2-stage1.md:855,1036,1107,1176`  
`docs/contracts/m1.md` §4 on `origin/dev`, lines 76–90

M1 revision 3.2 expressly limits `verify_app_peer` to admission to the waiting line. Acting on `Hello.replace` requires `verify_app_connection`, including the complete first-message checks on macOS.

This matters in two branches of `crates/atrium-daemon/src/server.rs` on `dev`. A version mismatch returns before `grant` at lines 243–248, and `without_place` goes directly to refusal at lines 135–142. Implementing replacement in either branch using S16's named primitive would bypass the stronger check. The current #44 work also leaves the mismatch branch for the later replacement task.

The contract also leaves unclear whether a verified replacement request is honoured when the daemon is full.

**Suggested wording**

> `verify_app_peer` grants only eligibility to wait for a place. After reading exactly one complete Hello, without reading ahead, a daemon may act on replace only for `role: App`, a different protocol version of at least 3, `replace: Some(mode)`, and a successful `verify_app_connection` under M1 §4 rule 1. Apply the same decision to seated and admitted overflow connections, including a waiting App whose place deadline expired. A failed App check answers “unverified client” and never requests a stop. Dev and Agent cannot request replacement.
>
> After successfully writing the replacement answer and half-closing, request the selected stop before waiting for the client's EOF. Preserve the bounded wait during shutdown. M2S1-07b also preserves M1 §4 rule 2 for every later App message, including binary stream frames.

Update the dependency description at line 1036 to name #44's connection verification.

### 4. High — The client cannot express the required handshake through the interface that #50 shipped

`docs/contracts/m2-stage1.md:72,82,330–345,840–847,1167–1169`  
`crates/atrium-host/src/peer.rs:156–184`

The new host declarations match §3.5. The integration contract is missing.

On `dev`, `crates/atrium-client/src/lib.rs:56–63` defines a `PeerCheck` returning a pid, path or path-valued error. It carries neither a distinct `Closed` result nor an operation using the original token after the reply.

`connection.rs:314–376` permits a missing pid on macOS, deserializes before the second check, and checks the ordinary connection again by pid and path. Replacement skips that second check. `app/src-tauri/src/upgrade.rs:291–334` stores the ordinary pin in shared state and discards the fresh replacement pin after comparing `ProcessIdentity`. That identity contains no audit-token generation.

A straightforward implementation could therefore compare two independently verified pids and paths, miss an `exec` of the same executable, or never check the replacement answer against its fresh token. A malformed answer can also reach the formatted serde error at `connection.rs:411` before any second-token check.

M2S1-18 has no explicit ownership of the client interface in `lib.rs`.

**Suggested wording**

> Transfer the App verification interface in `crates/atrium-client/src/lib.rs`, its callers and corresponding tests to M2S1-18 for this change. Each connection retains its own immutable verification result and an operation that completes the check against the same stream and original pin. Represent Closed separately from verification failure. A verified pid is mandatory once the check is active.
>
> For ordinary and replacement handshakes, run `before_hello` before the first write and `after_reply` immediately after reading the bounded first frame, before deserializing it or exposing any error derived from its contents. Then check the reply pid. Revalidate the ordinary connection's corroborating lock before publishing authority. For replacement, bind the fresh pin to the original verified generation and lock before sending Hello, and use the fresh pin for the reply. The replacement itself may release the lock.

Provide a host operation for comparing the private macOS generation if needed. Freeze that declaration alongside §3.5.

### 5. Medium — The client and daemon deadlines defeat the full-daemon guarantee

`docs/contracts/m2-stage1.md:851,1173–1178`  
`crates/atrium-daemon/src/server.rs:28–38` on `dev`

The existing deadlines are `HELLO_TIMEOUT = 5s`, `APP_PLACE_WAIT = 6s`, `REFUSAL_PATIENCE = 2s` and `FINISH_PATIENCE = 2s`. The actual client waits only five seconds for its reply in `crates/atrium-client/src/connection.rs:68,338–345`.

A silent connection can send a valid but unacceptable `Hello` just before its five seconds expire and then retain its seat through the new refusal wait. With every seat occupied this way, the app can time out before either a place or a refusal arrives. Even the existing silent-socket case has almost no client-side margin. The test client uses a 20-second deadline in `crates/atrium-daemon/tests/common/mod.rs:37`.

“A few seconds” also gives two implementers different upper bounds and leaves the behaviour of a client continuously sending data unspecified.

**Suggested wording**

> Allow at most `REFUSAL_PATIENCE` (2 s) for the complete refusal write and sending-half shutdown. On success, wait at most `REFUSAL_CLOSE_WAIT` (2 s) for EOF, discarding input with bounded memory and performing no further protocol work. Incoming data never extends the deadline. Close immediately on I/O failure.
>
> Set `APP_PLACE_WAIT` to `HELLO_TIMEOUT + REFUSAL_PATIENCE + REFUSAL_CLOSE_WAIT + 1 s`. Give the App handshake reply, including replacement, a separate deadline exceeding `APP_PLACE_WAIT + HELLO_TIMEOUT + REFUSAL_PATIENCE` by at least one second. Test with the production client.
>
> On entry to `Stopping`, cancel place and Hello waits immediately. Cap all outstanding refusal writes and close waits by the same daemon-wide `FINISH_PATIENCE` deadline. No individual connection starts a fresh shutdown allowance. `Draining` while turns remain is distinct from `Stopping`.

The numbers are my proposed concrete limits. Assign the cross-platform client timeout change as well. `FINISH_PATIENCE` bounds the connection-finishing phase, with session cleanup and lock release following it in `lib.rs:1262–1266,1298–1325`.

### 6. Medium — Permit ownership during admission and promotion is ambiguous

`docs/contracts/m2-stage1.md:1173–1178`

The two independent bounds fix the shared-pool problem found in the earlier reviews. However, “under a bound of its own ... until it ends” can reasonably be implemented by retaining the waiting permit for the lifetime of a promoted connection. Two long-lived promoted connections could then exhaust a test configuration's entire waiting allowance.

There is a second implementation trap. Spawning a task to classify every overflow connection and acquiring a permit afterwards leaves the classification tasks unbounded. Acquiring the ordinary refusal permit first recreates the original N11 problem.

**Suggested wording**

> Apart from the single connection being classified by the acceptor, every accepted connection is accounted for by exactly one of a seat, an ordinary refusal permit, or an App waiting permit. Classification must itself be bounded and must remain possible when ordinary refusal permits are exhausted. The two overflow pools each have `max_refusals` permits.
>
> A waiting App takes the next free seat ahead of new arrivals. Release its waiting permit immediately upon obtaining the seat. If its wait expires, retain its waiting permit through the refusal and close wait. Never transfer it to the ordinary refusal pool. Drop excess connections silently without spawning an unbounded task. `refusals_in_flight()` reports the sum of permits occupied in both overflow pools, at most twice `max_refusals`.

Define N11 in terms of peers failing M1's **pre-Hello** eligibility check. That check grants no authority and cannot guarantee that every admitted waiter is the genuine app.

Add a test keeping promoted connections alive while checking the count returns to zero and new waiters can enter. `crates/atrium-daemon/tests/socket.rs:330–346` drops each promoted test client before its final count assertion.

### 7. Medium — Disconnect classification and recovery leave honest users stranded

`docs/contracts/m2-stage1.md:827–845,847,855–858,884,891`

The contract distinguishes a pre-Hello empty close from a failed identity check only after steps 1–6 produced a `VerifiedDaemon`. A daemon dropping an excess connection may close before `peer_cred`, before the first token, or during inspection. The current client treats a failed App credential lookup as refusal at `connection.rs:296–300`.

There are also two different recovery failures on `dev`.

- `app/src/ui/ConnectionBanner.tsx:15–37,52–59` presents every `Incompatible` as an upgrade, including a same-protocol “too many clients”. `upgrade.rs:191–198` refuses to replace that protocol. The upgrade banner has no retry button.
- `connection.rs:431–437` treats any refusal with the expected pid and protocol as successful replacement, including an authority or capacity refusal. `upgrade.rs:419–430` can consequently report that it is waiting for running turns when no stop was requested.

The spike's 9c–9e establish that a half-close permits the final check and an immediate full close can make genuine and forged replies indistinguishable. Rejecting both after `ENOTCONN` is correct.

**Suggested wording**

> Before Hello, use a non-consuming one-byte receive on the actual socket. Only `EAGAIN`/`EWOULDBLOCK` means empty and connected. Any queued byte is a verification failure, including bytes followed by EOF. An empty EOF or confirmed empty reset means unreachable, including a disconnect before the first credential or token lookup. If the peer disappears during inspection, repeat the byte check before classifying the disconnect. Never downgrade a demonstrated identity mismatch or an unexplained inspection error to unreachable.
>
> After a complete reply, any token error, including `ENOTCONN`, refuses the frame. Show only locally established information and offer retry. If an older daemon closes too soon to verify, explain that the user may need to quit it manually. Never infer its version or offer replacement from that frame.
>
> A verified same-protocol capacity refusal offers retry without replacement. A replacement refusal must distinguish acceptance of the stop request from capacity or authority failure. Reserve the `Incompatible.message` value “replacement accepted” for a successfully authorized replacement request and require that value before reporting acceptance.

The reserved message is one possible solution preserving §3's frozen frame shape. Also replace “nothing is killed” after a failed replacement reply with “the app takes no further action based on that reply”. An already authorized daemon may have begun stopping. A fresh connection after independently established exit remains safe.

### 8. Medium — `own_install()` and the startup failure path need an explicit migration from #50

`docs/contracts/m2-stage1.md:82,823,1168`  
`crates/atrium-host/src/peer.rs:198–203`

On `dev`, `peer.rs:193–234` uses `current_exe()?.canonicalize()?` on **both** systems. `app/src-tauri/src/bridge.rs:239–271` already obtains the installation once when starting the App bridge, and `Upgrade` retains it. It does not rediscover the installation on each connection.

However, `bridge.rs:369–429` independently rediscovers the sibling executable each time the start hook executes. The installation failure branch logs the error and starts a client with the original options, including that hook. It does not guarantee the required restart instruction.

The spelling difference and deletion behaviour are measured in spike 1i and lines 105–109.

**Suggested wording**

> M2S1-18 replaces the macOS canonicalization introduced by M2S1-09. At App startup, capture the executable path from `proc_pidpath` once, retaining both the installation description and the sibling daemon path derived from that capture. Reconnect, replacement and automatic startup use the retained values. Linux is unchanged.
>
> A failed capture disables daemon startup, Hello and replacement for that App process. Show “Atrium couldn’t verify its daemon. Start Atrium again.” Retrying the connection does not silently choose another install.

Give 18 the necessary startup and error-reporting paths. Qualify the new `peer.rs` documentation until 18 supplies that behaviour. Test alternate path spelling, deletion before capture, and rename or deletion after a successful capture.

### 9. Medium — Rule 3 needs failure behaviour and a distinct App policy

`docs/contracts/m2-stage1.md:83,852,1179`

An implementation that logs a failed descriptor enumeration and continues could leave descriptor 20 usable through `/dev/fd`. Truncating enumeration at a convenient fixed limit has the same problem. Spike 7f–7g demonstrates why this matters.

“Before any file is opened” also needs qualification. The rule itself can open `/dev/null`, and spike line 90 reports that Rust startup had already populated closed standard streams.

I found no required inherited socket in Atrium's current daemon launch paths. `crates/atrium-host/src/lifecycle.rs:253–279,324–382,1299–1321` uses null input, log files or pipes, and a launchd configuration without socket activation. An external supervisor relying on inherited socket output would lose that output.

M1 §4 rule 4 on current `dev` deliberately preserves the App's socket-valued standard streams. The #44 brief explicitly leaves App startup to another issue using the helper from #46.

**Suggested wording**

> On macOS, the daemon's first application operation in main, before argument processing, diagnostics, provider-path discovery, thread creation or other application file opens, performs rule 3. Inspect the complete descriptor set, including high-numbered descriptors and duplicates. Preserve non-socket descriptors. If complete inspection, replacement or closure cannot be established, exit unsuccessfully without writing through an unverified standard stream. Inherited socket activation and socket-valued daemon logging are unsupported.
>
> The host cleanup helper has distinct App and Daemon policies. Both fill closed standard streams and close inherited sockets above 2. Only the Daemon policy replaces socket-valued standard streams. The App startup change has a named owner and depends on the helper.

Declare the shared helper's interface before its first consumer is dispatched.

### 10. Medium — Several incorrect implementations would pass the stated Test

`docs/contracts/m2-stage1.md:874–893,1035–1040,1107,1147,1167–1179`

The existing rows cover the spike's central examples, but they do not force all the checks to be implemented. For example, comparing only the pid after the reply can pass the child-sender test. Checking only descriptor 2 can pass the standard-stream test. Dropping every overflow client can satisfy the “reads no byte” part of the full-daemon test.

The row requiring a real `atriumd` to write to inherited standard error after the reply also conflicts with the intended effect of rule 3 unless the test controls the pre-`main` ordering or uses an instrumented peer.

**Suggested wording to add to the Test**

> Use synchronized peers to exercise the App checks independently of real-daemon startup cleanup. Require failures for an unchanged pid with a changed token generation after step 6, each of descriptors 0, 1 and 2, another holder replying after an empty peek, an intervening use by the verified process, and queued bytes followed by close. Exercise both Welcome and Incompatible, ordinary and replacement handshakes, including malformed replies. No unverified field or parser diagnostic reaches the window.
>
> With the real daemon, test complete, partial, malformed and absent Hello frames, both overflow pools independently and together, promotion while promoted clients remain connected, timeout without a seat, a client that trickles input after refusal, and stopping during every wait and refusal write. Exercise both replacement modes while full and with a failed App check. Test high-numbered inherited sockets, duplicate descriptors, preserved pipes and files, and cleanup before help or error output.
>
> Run the production-client deadline and recovery tests on both systems. The later of M2S1-18 and M2S1-07b runs the live macOS replacement test before the stage gate. Test actual pid reuse manually as already specified. Exercise foreign ownership with a simulated metadata predicate in ordinary CI and a separately recorded privileged integration test.

The foreign-owner distinction matters. The spike did not run that case, and `crates/atrium-host/tests/m2s1_daemon_peer.rs:192–209` on `dev` conditionally skips actual ownership changes without sufficient privilege. The existing predicate coverage needs a macOS counterpart.

Use barriers or controlled helper processes for ordering-sensitive assertions. Do not make a scheduler race the pass condition for CI.

## Answers to the eight review questions

1. **Does step 7 close the hole?** It rejects the measured straightforward substitutions and early replies under the tested orderings. Finding 1 leaves another plausible ordering. A passed or inherited silent duplicate survives both samples. Finding 2 covers the remaining session.

2. **Is the reasoning sound?** Only for process-generation continuity under the stated assumption about version reuse. An equal end token gives no history of descriptor ownership or intervening users. The standard-stream observation needs a timing argument beyond generation bracketing.

3. **Does it fail closed and usefully?** The complete-reply rule is sound, including `ENOTCONN`. Early disconnect classification, legacy-daemon recovery, capacity refusals and replacement acknowledgement need the distinctions in finding 7.

4. **Are the three rules sufficient and implementable?** Their basic operations fit the current daemon. They need coordinated deadlines, explicit permit transitions, startup failure behaviour and protection against outgoing descriptor inheritance. The supported launch mechanisms appear compatible with rule 3.

5. **Is it precise enough?** The new `BeforeHello` and `VerifiedDaemon` declarations agree with §3.5, including their macOS gates. Specify the client continuation and exact error classification. For `proc_pidfdinfo`, require a complete result of the expected kind, treat a non-Unix descriptor as unrelated, permit `EBADF` and `ENOTSOCK` only on the inspected remote descriptors, and reject short or unexpected results. Follow the spike's exact-size checks for private process information.

6. **Are ownership and order correct?** `#44 → M2S1-19 → M2S1-07b` for `server.rs` and 18 waiting for 09, 19 and the demonstration are correct. The remaining gaps are the client interface, shared startup helper, spawn protection, cross-platform timeouts, recovery UI and the live replacement test.

7. **Is the Test sufficient and runnable?** The manual real-pid-reuse exception is justified. Deterministic helper-based cases belong in CI. Actual foreign ownership and uninstrumented pre-`main` timing need explicit treatment. Finding 10 lists the missing assertions and ownership.

8. **Does it fit current `dev`?** #50 already caches the installation description, while its macOS path source and independently computed startup path need changing. Its client API and replacement implementation need explicit adaptation. #57 makes `verify_app_connection` mandatory for replacement and requires a different standard-stream policy in the App.

## What I checked and what I could not check

I read the complete `git diff origin/dev...HEAD`, the requested sections of `docs/contracts/m2-stage1.md`, both versions of M1 §4, the full spike report, relevant spike implementation, and all three earlier reviews.

I read the requested `origin/dev` versions of `peer.rs`, client `connection.rs`, `upgrade.rs`, daemon `main.rs`, `server.rs`, `conn.rs`, `lib.rs`, `tests/socket.rs` and `docs/contracts/m1.md`. I also traced the client interface, bridge, connection banner, lifecycle, supervision, terminal and notification paths, relevant tests, protocol limits, CI configuration, locked dependency sources and the available #44 branch.

The kernel and API conclusions above distinguish the repository's measurements from published source and my inferences. In particular, Apple's [socket information implementation](https://raw.githubusercontent.com/apple-oss-distributions/xnu/xnu-12377.121.6/bsd/kern/socket_info.c) supports the descriptor comparison used by the spike. The spike itself records the private `PROC_PIDUNIQIDENTIFIERINFO` ABI risk at lines 205–233. Its successful run on macOS 27.0.1 does not establish compatibility throughout the stated macOS 11+ range.

`git diff --check origin/dev...HEAD` passed. I could not run macOS, reproduce the inferred interleavings, execute the privileged ownership case or verify CI results. I performed no build or test run and made no changes.

🤖 Generated with [Claude Code](https://claude.com/claude-code)

