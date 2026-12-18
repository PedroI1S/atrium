# Handoff: S16-macos-identity

Model: Claude Opus 5.5 · Status: done, rework round 2

Branch `agent/opus/S16-macos-identity`, issue #7. Report: `docs/spikes/S16-macos-identity.md`.

**Result:** steps 2 to 6 of S16's macOS check work as written. **Step 1 needs a change, the handshake needs a step 7, and `atriumd` needs three rules**, so M2S1-18 waits for a `contract` issue.

## Review round 2
I checked every claim first. The findings were right. Two details differ from the review, with the evidence below.
1. **Major, the third rule for `atriumd`: fixed.** It is required everywhere, before `MACOS_DAEMON_CHECK` becomes `true`, and it covers descriptors 0 to 2 that are sockets or closed. 7f is now measured for a write, a read and a `poll`: each is enough, and the last two move no byte. Two limits that the review didn't have: opening the file or `select` isn't enough; and without the hardened runtime `dyld` can write to a named file before `main`, so before the rule runs. The report lists that under "What stays open".
2. **Minor, the contract text: fixed.** The order of the two checks before `Hello` is stated, with a case for why (9b). Items 4, 7 and 8 have their lines, the three rules have Test rows, and `BeforeHello` is macOS only.
3. **Minor, the spike: fixed.** The rule's prototype keeps closed streams open on `/dev/null`, and the list of sockets has no fixed limit (a socket above 5,000 descriptors is found). The new case failed with the old code: descriptor 0 became the next socket. One detail: a program started with a closed stream doesn't meet this in Rust, because Rust's start-up opens the stream on `/dev/null` before `main`. So the case closes the streams itself, at the start of `main`.

I also read the whole report for parts that disagree. Corrected: the verdict, the comparison table (both halves are now one row, the recommended one), "any use counts", and the list of calls that change the token.

## Review round 1
I checked every claim first. All four findings were right, and none is disputed.
1. **Major, step 7 can be got around: fixed, with one limit stated.** The token alone isn't sound (7c, 7d). Step 7 now also checks the daemon's standard streams, and `ENOTCONN` is refused after `Incompatible` too (9d, 9e). The report compares this with hardening `atriumd` and with a proof from the daemon's side. 7f needs the third rule for `atriumd` (round 2).
2. **Major, step 7 refuses an honest daemon: fixed.** A clean close before `Hello` is "disconnected", not a failed check (9a). A refusal before `Hello` would still be refused (9b), so the report proposes that `atriumd` never answers before it has read `Hello`.
3. **Minor, incomplete contract text: fixed.** `own_install()` is macOS only and uses `proc_pidpath` on the app's own pid. The report now has the `VerifiedDaemon` methods, the place in the handshake, M2S1-18's "steps 1–7", and real pid reuse as a test started by hand, not in CI.
4. **Minor, spike and citations: fixed, all five points.** 1a runs the whole step 7; in 6e the first process is a stranger; `map` checks that the range is free; an answer of 0 is an error of its own; the struct has Apple's field names.

## Done
- `spikes/s16-macos-identity/`: the checker with a pause point after each step and step 7 around the reply, a stand-in peer, and a runner for every case of the brief. Its own workspace; the only dependency is `libc`.
- The report: the verdict per step, the comparison for step 7, the contract text, the case table, the brief's five questions, and what wasn't tested.

## Not done
- A foreign-owned `atriumd`: it needs root.
- Only macOS 27.0.1 on an Apple M4 was run. For 14.2 (the contract's minimum) I only read Apple's published source.
- Nothing was run against the real `atriumd` or app.
- A process paused between `exec` and `main`, and a library put into `atriumd`: described in the report, not run.
- The three rules were tried in the stand-in, not in the real `atriumd`.

## Contract request
The exact text is in the report, under "Replacement text for the contract". I changed nothing in the contract.
1. **Step 1 and a new step 7 (needed),** with two methods on `VerifiedDaemon`, the rows for S16's Test, and "steps 1–7" in M2S1-18.
2. **Three rules for `atriumd` (all needed),** with their Test rows. They need an owner, because M2S1-18 doesn't have those files.
   - Send nothing before `Hello` is read.
   - After `Incompatible`, close only the sending half and wait briefly for the app to close.
   - On macOS, first in `main`: descriptors 0 to 2 that are sockets or closed become `/dev/null`, and every other inherited socket is closed.
3. **`own_install()` (a clarification),** macOS only.

## Definition of Done results
- `fish -c './spikes/s16-macos-identity/run.sh'`: exit 0; 66 rows, 67 facts, 0 unexpected, 10 gaps. Seven are accepted by the six steps or by the token alone, and step 7 refuses them. The other three are 7f (a write, a read, a `poll`): step 7 accepts them, and the third rule for `atriumd` closes them (7g).
- The pid reuse was real: 5 of 5 wanted pids came round, after 99,088 starts in 95 seconds.
- `cargo fmt --check`: pass. `cargo clippy --all-targets --locked -- -D warnings`: pass.
- After the run: no temp folder and no process of the spike left.
- The root workspace wasn't built or tested, as the brief asks.

## Gotchas
- The full run takes between about 100 and 200 seconds, nearly all for the reused pid. `--no-reuse` skips that and always exits non-zero.
- "GAP" rows are expected results. If macOS ever closes a gap, the run fails, so that somebody looks.
- `CFBundleExecutable` must stay `atrium`. If it named `atriumd`, step 3 would give the bundle's path.
- A second hard link to `atriumd` can make step 3 report the other name.

## Follow-ups
- The orchestrator opens the `contract` issue; M2S1-18 starts after it. The three rules for `atriumd` must be in before `MACOS_DAEMON_CHECK` becomes `true`.
- A choice for the contract's owner: `PROC_PIDUNIQIDENTIFIERINFO` is private. `proc_pidpath_audittoken`, which the SDK declares, could do the work of steps 2 and 6.
