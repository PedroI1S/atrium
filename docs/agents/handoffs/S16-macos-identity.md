# Handoff: S16-macos-identity

Model: Claude Opus 5.5 · Status: done, rework round 1

Branch `agent/opus/S16-macos-identity`, issue #7. Report: `docs/spikes/S16-macos-identity.md`.

**Result:** steps 2 to 6 of S16's macOS check work as written. **Step 1 needs a change and the handshake needs a step 7**, so M2S1-18 waits for a `contract` issue.

## Review round 1
I checked every claim first. All four findings were right, and none is disputed.
1. **Major, step 7 can be got around: fixed, with one limit stated.** The token alone isn't sound (7c, 7d). Step 7 now also checks the daemon's standard streams, and `ENOTCONN` is refused after `Incompatible` too (9d, 9e). The report compares this with hardening `atriumd` and with a proof from the daemon's side. 7f stays open until `atriumd` gives up the sockets it inherits.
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

## Contract request
The exact text is in the report, under "Replacement text for the contract". I changed nothing in the contract.
1. **Step 1 and a new step 7 (needed),** with two methods on `VerifiedDaemon`, the rows for S16's Test, and "steps 1–7" in M2S1-18.
2. **Two rules for `atriumd` (needed by step 7):** send nothing before `Hello` is read; after `Incompatible`, close only the sending half and wait briefly for the app to close. They need an owner, because M2S1-18 doesn't have those files.
3. **A third rule for `atriumd` (recommended):** on macOS, give up every inherited socket first in `main`. It closes 7f.
4. **`own_install()` (a clarification),** macOS only.

## Definition of Done results
- `fish -c './spikes/s16-macos-identity/run.sh'`: exit 0; 58 rows, 57 facts, 0 unexpected, 8 gaps. Seven are accepted by the six steps or by the token alone, and step 7 refuses them. The eighth is 7f, which step 7 accepts.
- The pid reuse was real: 5 of 5 wanted pids came round, after 99,030 starts in 97 seconds.
- `cargo fmt --check`: pass. `cargo clippy --all-targets --locked -- -D warnings`: pass.
- After the run: no temp folder and no process of the spike left.
- The root workspace wasn't built or tested, as the brief asks.

## Gotchas
- The full run takes between about 100 and 200 seconds, nearly all for the reused pid. `--no-reuse` skips that and always exits non-zero.
- "GAP" rows are expected results. If macOS ever closes a gap, the run fails, so that somebody looks.
- `CFBundleExecutable` must stay `atrium`. If it named `atriumd`, step 3 would give the bundle's path.
- A second hard link to `atriumd` can make step 3 report the other name.

## Follow-ups
- The orchestrator opens the `contract` issue; M2S1-18 starts after it. The two needed rules for `atriumd` must be in before `MACOS_DAEMON_CHECK` becomes `true`.
- A choice for the contract's owner: `PROC_PIDUNIQIDENTIFIERINFO` is private. `proc_pidpath_audittoken`, which the SDK declares, could do the work of steps 2 and 6.
