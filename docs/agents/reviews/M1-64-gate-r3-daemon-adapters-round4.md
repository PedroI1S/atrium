<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 4 = agent/sonnet/M1-64-gate-r3-daemon-adapters 9eeb54a..fd7be5a. 2026-12-09. -->

# M1-64 review, round 4 (Codex)

## Verdict

**request changes**

The inherited-environment and dangling-symlink regressions pass, but manager discovery still trusts mutable user-owned runtime paths, and the EACCES exception can discard protection for folders the user can later reach. Three majors remain. The endpoint presence rule and foreign-ownership exception need refinement by the orchestrator.

## Findings

### 1. Major — User-owned runtime paths do not establish manager identity or absence

- **Where / Problem / Fix:** `crates/atrium-host/src/lifecycle.rs:603–650`. A same-user process can rename `/run/user/<euid>/systemd` before daemon startup without stopping the running manager. Discovery then returns `NotConnected`, omitting manager-only prefixes without a gap. Creating a replacement directory also satisfies the presence check. Fixed socket names do not authenticate the intended manager: unsuccessful redirection raises the gap, but a successful query to a replacement endpoint returning plausible, incomplete paths does not. This includes whichever endpoint `systemctl` actually selects, including its private manager socket. The implementation follows the prescribed presence rule, but that rule is insufficient. Require trusted evidence for absence and endpoint identity, or fail closed when discovery cannot establish them. Add running-manager tests for runtime-directory concealment and successful endpoint substitution.

### 2. Major — Foreign-owned inaccessible ancestors can be replaced through writable parents

- **Where / Problem / Fix:** `crates/atrium-daemon/src/lib.rs:929,963–964`. For a manager-only path such as `/home/user/container/foreign/units`, let `foreign` be foreign-owned and untraversable, while `container` is user-owned and writable. Startup drops the prefix without a gap. The user can subsequently rename `foreign`, create an accessible replacement at the same spelling, and plant units there; changing the foreign directory’s mode is unnecessary. ACLs or group permissions granting parent write/search access permit the same replacement, subject to sticky-directory restrictions. Restrict the exception to an ancestor whose pathname cannot be replaced or redirected by the user; otherwise retain the gap. Add a replace-after-startup regression.

### 3. Major — Symlink failures check the wrong ancestor’s ownership

- **Where / Problem / Fix:** `crates/atrium-daemon/src/lib.rs:954–958`. When `canonicalize(next)` returns EACCES, the code checks `current`, the symlink’s containing directory, rather than the ancestor that actually denied traversal. For example, a link in a foreign-owned, searchable directory can point into a user-owned `0000` directory. The helper classifies this as a foreign-ancestor exception, discards the prefix, and raises no gap. The user can then chmod the actual blocker and write directly into the unprotected target. Walk symlink targets component by component to identify the actual blocker, or conservatively raise the gap when its identity cannot be established. Add this regression separately from the ordinary user-owned-ancestor case.

## Earlier findings

- Round 1 finding 1: Original permission-filter issue fixed; the new exception introduces finding 2 above.
- Round 1 finding 2: Fixed; path-count truncation remains removed.
- Round 1 finding 3: Fixed; prefix protection avoids directory listings.
- Round 1 finding 4: Fixed; apostrophe quoting remains P1-compatible.
- Round 1 finding 5: Resolved; manifest feature change remains removed.
- Round 2 finding 1: Fixed; output overflow fails closed.
- Round 2 finding 2: Fixed; missing `..` prefixes use the shared resolver.
- Round 3 finding 1: Inherited-environment steering fixed; endpoint trust remains finding 1 above.
- Round 3 finding 2: Fixed; dangling-link prefixes use the gate’s resolver and the regression passes.

## Checked and fine

- Passed with the authorized toolchain and target directory: dangling-link regression, both endpoint tests, seven `unit_folder` tests, and the foreign-owned-ancestor test.
- Production invocation clears the environment and supplies exactly the three stipulated variables. Present-manager query failures fail closed.
- Prefix resolution now directly calls the gate’s resolver; no separate prefix normalizer remains.
- Ordinary group/ACL access is evaluated by filesystem operations rather than inferred from ownership alone. ELOOP and directly encountered user-owned inaccessible ancestors retain the gap.
- Tests omit the adversarial cases above. The endpoint tests use scripts rather than a running manager. Old-code failure evidence was assessed from the diff and handoff; old revisions were not rerun.
- The additional M1-63 changes in the requested diff arrived through the `dev` merge. The two round 4 commits introduce no further implementation scope issue beyond CR-26 plumbing.
- No reviewer files were edited, created, deleted, or committed; the worktree remains clean.