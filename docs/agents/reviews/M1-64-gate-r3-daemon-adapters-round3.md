<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 3 = agent/sonnet/M1-64-gate-r3-daemon-adapters 1e678e8..9eeb54a. 2026-12-09. -->

# M1-64 review, round 3 (Codex)

## Verdict
**request changes**

The round 2 regression cases now pass, but discovery can still be steered into “no manager” through inherited environment variables, and dangling symlinks produce prefixes inconsistent with the gate’s resolver. Both can leave manager-only unit folders unprotected.

## Findings

### 1. Major — Inherited bus environment can suppress discovery

- **Where / Problem / Fix:** `crates/atrium-host/src/lifecycle.rs:633–639` inherits the daemon’s environment when launching `systemctl`. A daemon launched with `DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent` can query the wrong endpoint, receive a non-zero exit, and continue without extra paths or a gap—even while the real user manager loads units from additional folders. This concerns selecting the wrong manager endpoint, not the settled treatment of non-zero exits after connecting. Query the intended user manager independently of inherited bus overrides, and add a regression with a running manager and a redirected address.

### 2. Major — Dangling symlink prefixes retain the wrong spelling

- **Where / Problem / Fix:** `crates/atrium-daemon/src/lib.rs:764–766` treats successful `symlink_metadata` as an existing resolved component, then silently retains its spelling when canonicalization fails. With `/base/link -> /other/missing` and reported `/base/link/units`, startup stores `/base/link/units`. After `/other/missing/units` is created, a direct write there resolves outside the stored prefix. The gate explicitly expands dangling symlink targets before normalizing missing suffixes. Follow symlinks component by component, including dangling targets, or fail closed when normalization cannot establish protection. Add regressions for dangling targets created later and `..` after such links.

## Earlier findings

- Round 1 finding 1: Fixed; protection no longer depends on startup permissions.
- Round 1 finding 2: Fixed; entries beyond the former count caps remain protected.
- Round 1 finding 3: Fixed; prefix protection avoids folder and ancestor listing.
- Round 1 finding 4: Fixed; apostrophe quoting uses P1-supported syntax.
- Round 1 finding 5: Resolved; the manifest feature change was removed.
- Round 2 finding 1: Fixed for overflow and timeout; regression tests pass. Discovery steering remains finding 1 above.
- Round 2 finding 2: Fixed for the reported missing `..` case; regression passes. Symlink normalization remains incomplete as finding 2 above.

## Checked and fine

- All **28** `protected_service_files` tests and **6** host UnitPath tests passed using the authorized toolchain and target directory.
- The gap reaches the shared target-checking pipeline; no route-specific omission was found by inspection. Definitive HardDeny results retain precedence. New gap tests exercise only `Write`, so they do not independently establish every write route.
- Existing resolvable symlink ancestors, `..` past those symlinks, trailing slashes, and Unix non-UTF-8 bytes are preserved by the normalization and prefix plumbing.
- Overflow, timeout, and malformed output fail closed; absent-manager outcomes retain ordinary-write behavior.
- Old-code failures were assessed from the diff and handoff, without modifying revisions.
- No additional implementation scope issue beyond CR-26 plumbing was found. No files were edited and no commits were made.