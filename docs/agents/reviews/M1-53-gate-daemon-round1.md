# M1-53 review, round 1 (Sonnet)

Reviewer: Claude Sonnet 5.5, read-only, on `agent/opus/M1-53-gate-daemon` @ `a2ce4b76` (diff from `54a47d1d`). History: the first verification failed 8 daemon tests (synthetic approvals no longer rememberable: the missing app path beside the test binary in a huge `target/debug/deps` gave an `AnyTarget` gap); the worker now protects the app only when it exists. The re-verification on a merge with `dev` passed: fmt, clippy, protocol, `cargo test --workspace` 1210 passed / 0 failed, app checks, the M1 demo 27/27; no `unsafe` code outside `atrium-host` and `macos.rs`. Linux `cfg` code was read, not compiled.

**Verdict: request changes** (1 major, 3 minor, 1 nit). Under D-120 all five are rework.

## Findings
1. **[major] Linux: the systemd drop-in folder `atriumd.service.d` isn't protected** (`atrium-host/src/lifecycle.rs` `systemd_files` ~897-910, `KeepRunningFiles`; `atrium-daemon/src/lib.rs` `protected_paths` 742-768). Case: with keep-running on, an agent under FullAccess writes `~/.config/systemd/user/atriumd.service.d/x.conf` (`[Service]`, `ExecStart=`, `ExecStart=/tmp/evil`): Allow (Ask in Home), and systemd runs it at login instead of `atriumd`, the same persistence route as Neon 4 / Opus 1.1. **Fix:** add `<user_dir>/atriumd.service.d` (as a tree) to `KeepRunningFiles`, returned by `paths()`, protected whether or not it exists; `remove_keep_running_files` may remove it; tests with `atriumd.service.d/override.conf` in the daemon and lifecycle suites.

2. **[minor] "Protect the app only when it exists" leaves an avoidable gap** (`lib.rs:742-768`). An agent can create `<daemon folder>/atrium` where none exists (Write, `cp`, `mv`); nothing starts it automatically, but if the user launches it, a dev app rewrites `app-identity` for its own binary and becomes the trusted app. The window is a dev tree where the daemon started before `atrium` was built (or the app appeared later, unprotected for the daemon's life). **Fix:** at start, count the daemon folder's entries with a bounded read (stop at e.g. 4,096); in a small folder protect the missing app too, skip only past the count. Test: a small folder where a missing `bin/atrium` is protected, beside the existing 17,000-entry case.

3. **[minor] Linux: the real `XDG_CONFIG_HOME` can recreate the Unread-everything failure in the daemon tests** (`lib.rs:756-760`). `protected_paths` reads the process environment; the tests' daemon is the test binary in `target/debug/deps`, whose listing exhausts the aggregate cap (`folded_spellings`, `listing_caps`, sensitive.rs ~2846) before the service files; an uncached real `$XDG_CONFIG_HOME` ancestor then fails as `WalkCapReached`, the missing unit has no identity → `AnyTarget` → every call Unread. Case: Linux CI with `XDG_CONFIG_HOME=/home/u/.config`. **Fix:** an `Options` seam for it (default: read the environment); `Rig::options()` sets it unset.

4. **[minor] The m5 bound test can't fail** (`tests/socket.rs` `connections_without_a_place_never_grow_the_refusals_past_the_bound`). `refusals_in_flight()` is `max_refusals - available_permits`, so `<= MAX_REFUSALS` holds by construction; with `max_refusals = 0` it's always 0; refusals finish at once. **Fix:** `Fixed(me)`, `max_refusals = 2`, 32 places held by silent sockets; open 2 app connections (waiting, holding permits) → `refusals_in_flight() == 2`; a 3rd is closed at once, unanswered; free the places → both waiters get in. Drop the tautological asserts.

5. **[nit] `lib.rs:468`, the doc on `AppIdentitySource::Fixed` says "Compiled into release daemons"**; nothing uses it before M8 except tests. **Fix:** "release builds will use it once M8 packaging compiles the identity in (D-200); today a test seam".

## Notes for the orchestrator (outside the worker's paths)
1. **Core (M1-52's area):** a missing protected root under a capped listing yields an `AnyTarget` gap. The new service-file roots can hit it: more than 16k entries in an existing `~/Library/LaunchAgents` (an agent can create them; fail-closed, not a bypass), or an exhausted aggregate (finding 3). Same class as the existing missing credential roots in a huge home; realistic use is unaffected. Suggested core fix: scope the gap to `Through(parent identity)` for a missing root whose listing is capped.
2. `atrium-host/src/peer.rs:20` and contract `m1.md` §4 (lines 70-71) still describe the compiled-in release identity as current: add an "until M8 (D-200)" qualifier.
3. Contract §13 and the JSONL `agent` key on `session_started`: additive, still a `StoredEvent` (no `deny_unknown_fields`); §13 doesn't list keys exhaustively but implies every line except the damaged-message one is exactly a `StoredEvent`. Record it in §13 or `decisions.md`.
4. An agent can still plant its own login agent or `default.target.wants/evil.service`: the documented same-user limit, not this task's defect.
5. Record in `decisions.md`: the app-protection decision (finding 2's outcome), and that a dev `atriumd` blocks agent writes to `target/debug/atrium`.

## Checked and fine
- **M1:**
  - `keep_running_files` is the single source for install, remove and the daemon.
  - Both the `$XDG_CONFIG_HOME` and the `~/.config` spellings are protected.
  - The service files are protected whether or not they exist; `resolved()` follows §9's deepest-existing-ancestor rule; links at the plist path and linked homes are covered.
  - The macOS bundle case covers the whole `.app`, and the Linux `cfg` code reads clean.
- **m4:** `answer` returns `Unknown` for approvals via `binding()`, and the approval stays pending.
- **m5:**
  - `verify_app_peer` is right.
  - Non-app peers are refused at once; only the app waits (≤ 6 s), and the fair semaphore gives it the freed place.
  - Past the bound the stream is dropped; the limits and messages are unchanged.
- **m7:** `set_path_before_threads` runs in `main` before the runtime; `test-support` is a dev-dependency feature only; no `unsafe` code elsewhere.
- **m8:** `agent_name` in Markdown and JSONL; `starts_with` on the prefix; `ThreadCard.tsx` allowed; both directions tested.
- **M4's comment** agrees in `bridge.rs` and `main.rs`.
- **Tests:** temp homes, correct gating, owned paths; the regression test reproduces the real failure condition.
