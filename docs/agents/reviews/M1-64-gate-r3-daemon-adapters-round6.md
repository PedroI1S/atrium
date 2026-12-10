<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 6 = agent/sonnet/M1-64-gate-r3-daemon-adapters eb820d8..82ec6df (HEAD 3a7b793 merges dev). 2026-12-10. -->

# M1-64 review, round 6 (Codex)
## Verdict
**request changes**, because two path-based bypasses remain under gated calls. The round 5 reproductions are fixed, and all 36 protected-service tests pass, but the new tests omit missing ancestors redirected after startup and externally linked unit contents.

## Findings
### 1. Major — Missing ancestors can become unprotected redirecting links
- **Where / Problem / Fix:** `policy/gate.rs:184–255` and `atrium-daemon/src/lib.rs:920–940`. For a reported `/base/new/units` with `new` absent at startup, the link walk stops and protection retains `/base/new/units`. In FullAccess, `ln -s /alternate /base/new` names neither a protected destination nor a protected source, so it can receive Allow. A subsequent direct Write to `/alternate/units/evil.service` also falls outside the stored prefix, although the manager now reaches it through its reported path. Protect creation or replacement of unresolved traversal components, or fail closed when those dependencies cannot be secured. Add a regression checking both calls through the gate.

### 2. Major — Unit and drop-in links can expose unprotected contents
- **Where / Problem / Fix:** `atrium-daemon/src/lib.rs:920–940` and `policy/gate.rs:410–471`. The new walk follows links along the unit-folder pathname, but never links inside that folder. Suppose a manager-only folder contains `atriumd.service.d/override.conf -> /home/user/proj/override.conf` before startup. A gated Write to the external target can receive Allow while changing configuration the manager loads. The existing `entry_and_target` protection for default service names does not cover arbitrary manager-only drop-ins. Protect externally linked configuration targets, or fail closed where their protection cannot be established; add a gated regression.

## Earlier findings
- Round 1 finding 1: Original permission filtering fixed; remaining traversal gap is finding 1 above.
- Round 1 finding 2: Fixed; path-count truncation remains removed.
- Round 1 finding 3: Fixed; prefix checks avoid folder listing.
- Round 1 finding 4: Fixed; apostrophe quoting remains P1-compatible.
- Round 1 finding 5: Resolved; manifest feature change removed.
- Round 2 finding 1: Fixed; discovery overflow fails closed.
- Round 2 finding 2: Fixed for missing `..` normalization.
- Round 3 finding 1: Fixed; inherited environment no longer selects discovery’s endpoint.
- Round 3 finding 2: Existing dangling links resolve consistently; later ancestor creation remains finding 1 above.
- Round 4 finding 1: Direct runtime-path mutations protected; manager controls now Ask.
- Round 4 finding 2: Direct blocker replacement protected; remaining traversal gap is finding 1 above.
- Round 4 finding 3: Actual blocker identification fixed.
- Round 5 finding 1: Reported existing-ancestor-link case fixed; missing-ancestor variant remains finding 1 above.
- Round 5 finding 2: Fixed; listed service-manager controls produce Unread (program).

## Checked and fine
- All **36 protected-service tests passed**, including both new link regressions.
- Manager-name folding covers case and path-qualified names. Modeled `env`, `command`, `nice`, and `timeout` wrappers expose the inner program; unsupported forms Ask. `sudo`, including same-user invocation, encounters the privilege hard deny.
- The new Unread (program) branch applies only to manager-control entries; other outside-model programs retain their prior behavior.
- Both fixes have regression coverage that fails against the old implementation by inspection. Old revisions were not rerun. The new manager-control tests are in `atrium-core`, outside the authorized test packages, so I reviewed them without executing them.
- The two findings follow from code inspection; their missing cases were not executed. No reviewer files were edited, created, deleted, or committed; the worktree remains clean.