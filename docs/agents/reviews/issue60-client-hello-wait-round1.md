# issue60-client-hello-wait review, round 1 (Sonnet)
Reviewed by a Claude Sonnet subagent, the exception to the pairing rule that D-P016 allows while `agy` has no quota.

## Verdict
**request changes**

One finding, in the handoff only. I found no fault in the code.

## Findings

### 1. The handoff leaves out what changes at a full daemon of another version (low)
`docs/agents/handoffs/issue60-client-hello-wait.md:3`, `:20`, `:31-32`

- **What the text says:** line 3 says that if no place frees, "the app tries again". The "No place frees in 6 s" row (line 20) says the same. "What a user can still notice" names only the daemon that never answers.
- **What the code does:** this holds only for a daemon of the client's own version. For another version, `connection.rs` ends in the final `Incompatible` arm.
- **Case:** the app was upgraded, the old daemon's places are all taken, and it has the current 6 s wait for the app.
  - **On `dev`:** the app gives up at 5 s and stays "Connecting". It shows the upgrade banner only once it gets a place.
  - **Now:** at 6 s it stops with the banner "from another version of Atrium", with "too many clients" as its message, and does not try again by itself. While the daemon stays full, "Restart it" fails with "Atrium couldn't verify its daemon (<socket>)", because `replace_hello` now returns that error.
- **Scope of the fault:** stopping there is the intended rule, and line 9 says "another version (full or not)". The fault is that lines 3 and 20 contradict it, and the user-visible difference is not listed.
- **Fix:** limit lines 3 and 20 to "a daemon of the app's version". Add the other-version case, including the Restart error while the daemon is full, to the table or to "What a user can still notice".

## Already on dev
- **The daemon ignores `Hello.replace`** (`crates/atrium-daemon/src/server.rs:240-253`). It answers "protocol version mismatch" and keeps running, so `replace_hello` returns `Ok` for a daemon that does not stop. S16 asks for this, and `m2-stage1.md` assigns it to M2S1-07b. This change neither adds it nor makes it worse.
- **A failed second replace drops the wait** (`app/src-tauri/src/upgrade.rs:457`, `:515`). `replace` cancels the running wait first and does not restart it when `stop` fails. For example, "Interrupt and restart now" fails after "Restart when the turns finish". The app then does not reconnect by itself when the old daemon exits. On `dev` any error does this, including the 5 s timeout at a full daemon.

## Checked and fine
- **The wait:** the only client `Hello` read now waits 8 s, against the daemon's 6 s, from both `run` and `replace_hello`. Connecting and writes stay at 5 s.
- **The retry rule:** it needs the App role, the client's own version and the exact message. It is applied after both peer checks and the pid comparison; macOS's interim rule has no pid to compare, as before. Every retry goes through the backoff.
- **Start hook:** it runs as it does for any `Unreachable`, including a wait that ended at 5 s.
- **`replace_hello` and its caller:** "too many clients" is no longer reported as replaced. `upgrade.rs:515` re-checks whether the daemon has gone, and otherwise passes the error to the banner's toast, which lets the user try again.
- **An unverifiable app at a full daemon:** retrying is safe and acceptable. Nothing is granted, attempts are at most about one a second after the first few, and "unverified client" is still final once a place frees. While the daemon stays full, the window shows "Connecting".
- **Tests:**
  - Read against their rules, each would fail without it. I did not run them.
  - The first test's silent connections and semaphore are scripted. What it actually checks is the 2 s left after subtracting the daemon's wait, as the handoff explains.
  - That the two callers pass `ANSWER_TIMEOUT` is untested, and the handoff says so.
- **`include_str!`:** both paths resolve inside the workspace, are used only under `cfg(test)`, and the crate is not published. The coupling to the daemon's line is disclosed.
- **Comments:** those in `connection.rs`, `delivery.rs` and `types.ts` agree with the code.

## Added by the orchestrator
The tests were run with each rule taken out. One of them doesn't notice: with `within(codec::read_control(&mut reader))` in place of `within_limit(patience, …)`, `a_daemon_that_never_answers_is_given_up_when_the_wait_is_over` still passes. Both limits are then `IO_TIMEOUT`, they end together, and the inner one is looked at first. The other six that were tried fail the tests that the handoff names.
