# Handoff: S16-macos-identity

Model: Claude Opus 5.5 · Status: done

Branch `agent/opus/S16-macos-identity`, issue #7. Report: `docs/spikes/S16-macos-identity.md`.

**Result:** steps 2 to 6 of S16's macOS check work as written. **Step 1 needs a change**, so M2S1-18 waits for a `contract` issue.

## Done
- `spikes/s16-macos-identity/`: the checker with a pause point after each step, a stand-in peer, and a runner for every case of the brief. Its own workspace; the only dependency is `libc`.
- The report: the verdict per step, the case table, the brief's five questions, and what wasn't tested.
- The pid reuse was real: all 5 wanted pids came round, after about 99,000 starts.

## Not done
- A foreign-owned `atriumd`: it needs root.
- Only macOS 27.0.1 on an Apple M4 was run. For 14.2 (the contract's minimum) I only read Apple's published source.
- Nothing was run against the real `atriumd` or app.

## Contract request
The exact text is in the report, under "Replacement text for the contract". I changed nothing in the contract.
1. **Step 1 (needed):** the token describes the process that last used the socket, read when the app asks. Three cases pass all six steps while another process holds the connection.
2. **A new step 7 (needed):** nothing may wait on the socket before `Hello`, and after `Welcome` the token must still equal step 1's. It refused all three cases and accepted the honest daemon.
3. **`own_install()` (a clarification):** spell the app's own folder with `F_GETPATH`. Otherwise a good daemon can be refused.

## Definition of Done results
- `fish -c './spikes/s16-macos-identity/run.sh'`: exit 0; 43 rows, 40 facts, 0 unexpected, 3 gaps (6e, 7a, 7b; each refused by step 7).
- `cargo fmt --check`: pass. `cargo clippy --all-targets --locked -- -D warnings`: pass.
- After the run: no temp folder and no process of the spike left.
- The root workspace wasn't built or tested, as the brief asks.

## Gotchas
- The full run takes about 100 seconds, nearly all for the reused pid. `--no-reuse` skips that and always exits non-zero.
- "GAP" rows are expected results. If macOS ever closes a gap, the run fails, so that somebody looks.
- `CFBundleExecutable` must stay `atrium`. If it named `atriumd`, step 3 would give the bundle's path.
- A second hard link to `atriumd` can make step 3 report the other name.

## Follow-ups
- The orchestrator opens the `contract` issue for step 1 and step 7; M2S1-18 starts after it.
- A choice for the contract's owner: `PROC_PIDUNIQIDENTIFIERINFO` is private. The public `proc_pidpath_audittoken` could do the work of steps 2 and 6.
