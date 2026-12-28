# Review: contract-s16-macos (PR #45, issue #43) — round 3

- **Reviewed range:** `8f0cda4a..1db37abc` (full PR `origin/dev..1db37abc`, branch `pedro/contract-s16-macos`)
- **Files changed in round 3:** `docs/contracts/m2-stage1.md`, `docs/agents/reviews/contract-s16-macos-round2.md`
- **Verdict:** **approve** (0 findings)

## Round 2 findings check

1. **Finding 1 (Minor) — Closed.** `docs/contracts/m2-stage1.md:1175-1178` cleanly separates non-app connections without a place (refusal bound `max_refusals`, held through the wait after `Incompatible`) from the verified app waiting without a place (its own bound of `max_refusals`, closed silently past it, same `HELLO_TIMEOUT` + `Incompatible` + close-wait rules if `APP_PLACE_WAIT` expires, and `refusals_in_flight` counting both bounds). The N11 bullet follows directly from the two bounds, and the stop bullet covers connections still waiting for a place or for `Hello`.
2. **Finding 2 (Minor) — Closed.** §2 line 83 now gives M2S1-19 `MAX_REFUSALS`, `max_refusals`, `refusals`, any separate bound for the waiting app, and `refusals_in_flight` in `crates/atrium-daemon/src/lib.rs`, with no overlap with any other open task. Traced against `crates/atrium-daemon/tests/socket.rs:285-348`: with both bounds sized to `options.max_refusals` and `refusals_in_flight()` summing both, two waiting app connections report `2`, a third closes immediately with no bytes sent, and freeing two places lets both in and returns `refusals_in_flight()` to `0` without changing `socket.rs`.

## Findings

None.

## What I ran / could not check

- Read-only contract diff review (`git diff 8f0cda4a 1db37abc -- docs/contracts`); no Rust code changed since `8f0cda4a` (where `cargo fmt --all --check`, `cargo clippy -p atrium-host --all-targets -- -D warnings`, and `cargo test -p atrium-host --lib` passed on macOS).
- Could not check Linux builds or GitHub Actions CI for `1db37abc`.
