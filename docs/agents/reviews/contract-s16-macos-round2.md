# Review: contract-s16-macos (PR #45, issue #43) — round 2

- **Reviewed range:** `23a61d22..8f0cda4a` (full PR `origin/dev..8f0cda4a`, branch `pedro/contract-s16-macos`; `23a61d22` only merges `origin/dev`)
- **Files changed in round 2:** `docs/contracts/m2-stage1.md`, `crates/atrium-host/src/peer.rs`, `docs/agents/reviews/contract-s16-macos-round1.md`
- **Verdict:** **rework** (0 major, 2 minor, 0 nit)

## Round 1 findings check

1. **Finding 1 (Major) — Closed.** `docs/contracts/m2-stage1.md:855` now states that the app reads `Incompatible`, checks it (on macOS with step 7), closes that connection, and only then waits for the lock to be released, while a stopping daemon keeps an `Incompatible` connection until the app closes it, within `FINISH_PATIENCE`. Line 1177 matches this on shutdown.
2. **Finding 2 (Major) — Partially closed (see Findings 1 and 2 below).** Seated places (`MAX_CONNECTIONS`), `HELLO_TIMEOUT`, silent close on timeout/overflow, N11 app priority, and `FINISH_PATIENCE` are now explicit, but bullets 2 and 3 still contradict each other on which bound applies to the verified app, permit retention during the post-`Incompatible` wait and app stop/fallback are omitted, and §2's new `lib.rs` scope omits `refusals_in_flight` needed by an existing unowned M1 test.
3. **Finding 3 (Minor) — Closed.** §2 line 83 notes `from #44 when it merges`, §8 line 1036 replaces `#43` with `#44 (verify_app_peer, also in server.rs)`, and line 1040 states `#44, M2S1-19, 07b`.
4. **Finding 4 (Minor) — Closed.** Line 889 states that the ignored real-pid-reuse tests in `m2s1_daemon_peer_hostile_macos.rs` are the one exception to §8's un-ignored-stubs rule, and that the two pid-reuse stubs in `m2s1_daemon_peer.rs` run in CI using exit or `exec`.
5. **Finding 5 (Minor) — Closed.** Lines 1147, 1169, and 1172 cleanly partition hostile-test ownership: M2S1-19 owns the hostile version of its macOS row in `m2s1_step7.rs`, M2S1-18 owns its own macOS rows, and M2S1-13b (which transitively depends on M2S1-19 via M2S1-07b) owns the cross-platform rows.
6. **Finding 6 (Minor) — Closed.** Line 1187 accurately states that five of the six steps work as written, step 1 needed a clarification, and step 7 plus `atriumd`'s three rules are amended in `#43` with Astra's review before M2S1-18 starts.
7. **Finding 7 (Minor) — Closed.** `crates/atrium-host/src/peer.rs:198-200` now distinguishes Linux's canonical executable path from macOS's `proc_pidpath` spelling read once at start and kept (not `realpath`'s).
8. **Finding 8 (Nit) — Closed.** `BeforeHello` is listed in §3's runtime types at line 102.

## Ownership check (`crates/atrium-daemon/src/lib.rs`)

Checked §2 of `docs/contracts/m2-stage1.md` and all open issues/PRs: no other open task owns `MAX_REFUSALS`, `Options::max_refusals`, `Inner::refusals`, or `Daemon::refusals_in_flight` in `crates/atrium-daemon/src/lib.rs`. (The contract row owns only the frozen `lib.rs` init/recovery call sites.)

## Findings

1. **[Minor] `docs/contracts/m2-stage1.md:1175-1177` — M2S1-19 requirement 2 bullets 2 and 3 contradict each other and leave overflow permit-retention, app fallback, and app-wait stop unspecified**
   - **Why:**
     - Bullet 2 (line 1175) states unqualified `"without a place, a connection counts against the refusal bound (max_refusals) ... Past the bound it is closed at once, with no byte sent"`, which literally contradicts bullet 3 (line 1176) right below it, where `"the refusal bound is full of silent connections, and the app still gets the next free place"` under its own wait bound.
     - Bullet 2 does not state that a connection without a place keeps its permit until it ends, `"the wait after Incompatible included"` (unlike bullet 1 for `MAX_CONNECTIONS`). Releasing the permit before rule 2's wait would allow unbounded tasks.
     - Bullet 3 does not state what happens when the verified app waits under its own bound and `APP_PLACE_WAIT` expires with no place freed (rule 1 still requires waiting at most `HELLO_TIMEOUT` for `Hello` before sending `Incompatible`, keeping its wait permit until it ends, and connections past the app's own wait bound are closed at once with no byte sent).
     - Bullet 4 (line 1177) says `"a connection that still waits for Hello ends at once"`, which leaves unspecified an app still waiting for a place (`APP_PLACE_WAIT`) before `Hello` when the daemon stops.
   - **Fix:** Scope bullet 2 to non-app connections without a place and add `"keeping its permit until it ends, the wait after Incompatible included"`; state in bullet 3 that the verified app waits under its own bound (sized by `max_refusals`, closed at once with no byte sent past it, and if no place frees within `APP_PLACE_WAIT` it follows the same `Hello`-wait and post-`Incompatible` wait rules while keeping its permit until it ends); and change bullet 4 to `"a connection that still waits for a place or for Hello ends at once"`.

2. **[Minor] `docs/contracts/m2-stage1.md:83` — M2S1-19's `lib.rs` ownership omits `refusals_in_flight` and the separate app-waiter bound, which an unowned M1 test asserts**
   - **Why:** §2 line 83 limits M2S1-19 in `crates/atrium-daemon/src/lib.rs` to `"only the bounds on refused connections (max_refusals, refusals)"`. However, the existing M1 test `past_the_refusal_bound_a_connection_is_closed_at_once_and_the_waiters_still_get_in` in `crates/atrium-daemon/tests/socket.rs:285-348` (not owned by any M2S1 task) sets `options.max_refusals = 2`, opens two **app** connections without a place, waits on `Daemon::refusals_in_flight() == 2`, and checks that a third app connection is closed at once. In `crates/atrium-daemon/src/lib.rs:1279-1286`, `refusals_in_flight()` reads only `self.inner.refusals.available_permits()`. Once M2S1-19 gives the verified app its own wait bound so silent non-app connections cannot starve it (requirement 2 bullet 3), `lib.rs` must also hold that bound and update `refusals_in_flight()` (and its doc comment) to cover it, or `tests/socket.rs:315` will hang at `0`.
   - **Fix:** Broaden §2 line 83's `lib.rs` clause to: ``in `crates/atrium-daemon/src/lib.rs`, only the bounds on connections without a place (`MAX_REFUSALS`, `max_refusals`, `refusals`, any separate app-waiter bound, and `refusals_in_flight`)``.

## What I ran

- `cargo fmt --all --check` — passed
- `cargo clippy -p atrium-host --all-targets -- -D warnings` — passed (macOS)
- `cargo test -p atrium-host --lib` — passed (21 passed, 0 failed, macOS)

## What I could not check

- Linux compilation and clippy (`#[cfg(target_os = "macos")]` gating on non-macOS targets)
- Full workspace build/tests (`cargo check --workspace`)
- GitHub Actions CI on PR #45 at `8f0cda4a` (no commit statuses reported yet)
