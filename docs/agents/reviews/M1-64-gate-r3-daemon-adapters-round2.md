<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 2 = agent/sonnet/M1-64-gate-r3-daemon-adapters 7b0116f..1e678e8. 2026-12-09. -->

# M1-64 review, round 2 (Codex)

## Verdict

**request changes**

The round 1 regression tests pass, but manager-output overflow fails open, and missing prefixes containing `..` can miss resolved write targets. Both need fixes and regression tests before approval.

## Findings

### 1. Major — Output overflow discards manager-only protection

- **Where / Problem / Fix:** `crates/atrium-host/src/lifecycle.rs:678` returns an error above 1 MiB, but `crates/atrium-daemon/src/lib.rs:1025–1031` logs that error and substitutes empty output. Startup continues with defaults, leaving manager-only search folders unprotected. No gap fails closed. Preserve an explicit discovery failure that blocks affected writes, or refuse startup on overflow. Test oversized output end to end, including a manager-only folder.

### 2. Major — Missing prefixes containing `..` are not resolved consistently

- **Where / Problem / Fix:** `crates/atrium-daemon/src/lib.rs:735–749`, now used by `systemd_user_paths`, can retain an unresolved prefix. For example, with `/base/new` absent, `/base/new/../units` cannot canonicalize; traversal stops at the `..` component because `file_name()` returns `None`, and the original path survives. After those directories are created, writes resolve to `/base/units/file`, which does not match the stored prefix. Normalize missing suffixes consistently with the gate’s resolver, preserving existing symlink semantics. Add a startup-missing, later-created regression using `..`.

## Round 1 findings

- **1:** Fixed for permission changes: protection no longer depends on writability; regression passes.
- **2:** Fixed: all parsed entries survive, including 65, 1025 and 1100; regression passes. Output overflow remains finding 1 above.
- **3:** Fixed for tested huge ancestors, missing folders and padding after startup; regressions pass.
- **4:** Fixed: apostrophe quoting passes through P1, including credential-denial checks.
- **5:** Resolved: the `fs` feature was removed; D-234 also authorized it if needed.

## Checked and fine

- All **25** `protected_service_files` tests passed.
- Six host UnitPath tests, Codex array quoting/invalid-array tests, and the apostrophe P1 regression passed.
- Tested routes include Write/Edit, `cp`, `mv`, `ln -sf`, `tee` and `rm`. Prefixes bypass protected-folder discovery and alias rooting, avoiding listing their folders or ancestors for ordinary writes.
- Coverage remains incomplete for symlinked ancestors, `..`, shell redirection, directory destinations and missing folders created later. Existing tests do not establish every requested route.
- Old-code failures were assessed from the diff and handoff; I did not independently rerun old revisions because that would require changing files.
- Additional implementation paths are plumbing covered by CR-26; review/decision documents came through orchestrator commits.
- No files were edited and no commits were made.