<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 5 = agent/sonnet/M1-64-gate-r3-daemon-adapters fd7be5a..eb820d8. 2026-12-09. -->

# M1-64 review, round 5 (Codex)
## Verdict
**request changes**

Direct runtime-path and blocker mutations are now protected, and all 34 protected-service tests pass. Two bypasses remain under D-237’s gated-call threat model: replacing an ancestor symlink can redirect a unit folder outside the stored prefixes, and manager-control commands can perform implicit protected writes while receiving Allow. Both conclusions follow from code inspection; no files were changed.

## Findings
### 1. Major — An ancestor symlink can redirect the protected unit spelling
- **Where / Problem / Fix:** `crates/atrium-daemon/src/lib.rs:922–934`. Suppose the reported path is `/base/link/locked/units`, with `link -> /real` and `/real/locked` untraversable. Stored prefixes are `/base/link/locked/units` and `/real/locked`. In FullAccess, `rm /base/link` checks `/base/link` and its resolved target `/real`; neither is protected. After that allowed call, `ln -s /alternate /base/link` is also allowed. A direct Write to `/alternate/locked/units/evil.service` then receives Allow, although the manager reaches it through its original unit-path spelling. Protect mutation of symlinks and other traversal dependencies above the blocker, or fail closed where those dependencies cannot be secured. Add a regression checking each call through the gate.

### 2. Major — Manager commands can install units through implicit writes
- **Where / Problem / Fix:** `crates/atrium-core/src/policy/v4/tools.rs:505–515`, together with the runtime-prefix protection in `crates/atrium-daemon/src/lib.rs:915–918`. `systemctl`, `dbus-send`, and `busctl` are absent from both the modeled-tool and explicit outside-model tables. They receive candidate-path checks without automatic Unread. Thus, with ordinary clear operands, FullAccess allows `systemctl --user link /home/user/proj/evil.service`, which installs a link inside a protected unit folder without naming that destination. Bus calls can likewise request implicit manager writes. D-225 only forces Ask when an Unread part actually exists. Classify these operations as non-rememberable Asks or model and check their implicit destinations; add gated regressions.

## Earlier findings

- Round 1 finding 1: Original permission filter fixed; traversal redirection remains finding 1 above.
- Round 1 finding 2: Fixed; path-count truncation remains removed.
- Round 1 finding 3: Fixed; prefixes avoid directory listings.
- Round 1 finding 4: Fixed; apostrophe quoting remains P1-compatible.
- Round 1 finding 5: Resolved; manifest feature change remains removed.
- Round 2 finding 1: Fixed; discovery overflow fails closed.
- Round 2 finding 2: Fixed for missing `..` paths.
- Round 3 finding 1: Inherited-environment steering fixed.
- Round 3 finding 2: Dangling-link resolution fixed; mutable traversal dependencies remain finding 1 above.
- Round 4 finding 1: Direct runtime-path attacks fixed under D-237; implicit manager writes remain finding 2 above.
- Round 4 finding 2: Direct blocker replacement fixed; ancestor-symlink redirection remains finding 1 above.
- Round 4 finding 3: Actual blocker identification fixed; ancestor-symlink redirection remains finding 1 above.

## Checked and fine

- All **34 protected-service tests passed** with the authorized toolchain and target directory.
- Direct writes, chmod, rename, replacement and link-over operations on tested runtime paths and blockers are denied.
- `find_traversal_blocker` follows symlink targets using the gate’s filesystem primitives. No separate mismatch was found in its component, `..`, or hop handling; unidentified blockers retain the gap.
- Stable symlink spellings resolve consistently. Finding 1 concerns changing those links afterward.
- `systemctl --user set-environment`, `dbus-send`, and `busctl` currently receive unknown-tool path checks and can be Allow with clear operands. `systemd-run` is a code runner and produces Unread, hence a non-rememberable Ask.
- The handoff records old-code failures for three round 5 regressions. Those failures were not independently rerun; the link-loop gap already existed.
- No implementation scope expansion beyond CR-26 plumbing was found. Decision and review documents arrived through the orchestrator merge.
- The worktree remains clean; no reviewer files were edited, created, deleted, or committed.