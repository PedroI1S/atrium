<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 7 = agent/sonnet/M1-64-gate-r3-daemon-adapters f62155b. 2026-12-10. -->

# M1-64 review, round 7 (Codex)

## Verdict
**request changes**

The original round 6 cases are fixed, and all 39 protected-service tests pass. However, dangling configuration links retain a gated redirection bypass, and entry metadata errors can silently omit D-239’s required gap. These conclusions follow from code inspection; the additional cases were not executed.

## Findings

### 1. Major — Missing ancestors of config-link targets remain redirectable
- **Where / Problem / Fix:** `crates/atrium-daemon/src/lib.rs:978–982`. Suppose an existing `atriumd.service.d/override.conf` links to `/proj/new/override.conf`, with `new` absent at startup. Discovery protects the resolved filename but never calls `first_missing_component` for this configuration path. In FullAccess, `ln -s /alternate /proj/new` can receive Allow, followed by an allowed Write to `/alternate/override.conf`, changing configuration reached through the existing link. Apply missing-component protection to configuration-link targets too, or raise the gap. Add a regression checking both calls through the gate.

### 2. Minor — Unreadable entry metadata silently counts as a non-link
- **Where / Problem / Fix:** `crates/atrium-daemon/src/lib.rs:972–976`. `symlink_metadata(...).unwrap_or(false)` treats every metadata failure as successful discovery of a non-link. For example, a readable but unsearchable drop-in directory can enumerate names while metadata checks on its entries return EACCES; discovery then reports completeness without inspecting their targets. D-239 requires unreadable entries to raise the gap. Distinguish acceptable absence from inspection errors, fail closed on the latter, and test an enumerable directory whose entries cannot be inspected.

## Earlier findings

- Round 1 finding 1: Fixed; startup writability filtering remains removed.
- Round 1 finding 2: Fixed; path-count truncation remains removed.
- Round 1 finding 3: Fixed; prefix protection avoids gate directory listing.
- Round 1 finding 4: Fixed; apostrophe quoting remains P1-compatible.
- Round 1 finding 5: Resolved; manifest feature change removed.
- Round 2 finding 1: Fixed; discovery overflow fails closed.
- Round 2 finding 2: Fixed; missing `..` normalization uses the shared resolver.
- Round 3 finding 1: Fixed; inherited environment no longer selects the endpoint.
- Round 3 finding 2: Fixed for unit paths; configuration-target variant is finding 1 above.
- Round 4 finding 1: Resolved under D-237/D-238; runtime paths are protected and manager controls Ask.
- Round 4 finding 2: Fixed; blockers and unit-path traversal dependencies are protected.
- Round 4 finding 3: Fixed; actual traversal blockers are identified.
- Round 5 finding 1: Fixed for unit-path ancestor links.
- Round 5 finding 2: Fixed; service-manager controls produce Unread (program).
- Round 6 finding 1: Fixed for the reported missing unit-path ancestor.
- Round 6 finding 2: Fixed for existing resolvable configuration targets; incomplete for dangling targets as described above.

## Checked and fine

- All **39 protected-service tests passed** with the authorized toolchain and target directory, including all three round 7 regressions.
- Config discovery lists at most 1,025 entries per drop-in directory to detect overflow, without recursion. Link chains use the gate’s bounded resolver.
- Existing resolved config targets and links are protected; direct additions inside protected unit folders are denied.
- `systemd-run` reaches the outside-model manager-control branch before its TOOLS row. Home read-only eligibility stays false; uncovered Unread requires Ask.
- The seven generated documentation rows match the added outside-model entries.
- Production `MAX_*` constants and compute/allocation budgets are unchanged against merged dev. The `r8` edit changes only the test’s supplied budget; increased table-scan charging explains the edge shift.
- The new regressions fail against the previous implementation by inspection. Old revisions and core-only tests were not executed; the precise 34,822/34,823 boundary was not independently rerun.
- No reviewer files were edited, created, deleted, or committed.