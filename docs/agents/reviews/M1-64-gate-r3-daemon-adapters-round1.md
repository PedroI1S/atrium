<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 1 = agent/sonnet/M1-64-gate-r3-daemon-adapters 294eb04..7b0116f. 2026-12-09. -->

# M1-64 review, round 1 (Codex)

## Verdict

**request changes**

The existing tests pass, but folder filtering still permits self-protection bypasses and ordinary-write failures. Codex quoting also produces a P1 unsupported escape for apostrophes. These cases need regression tests.

## Findings

### 1. Major — Startup writability does not establish that a folder is safe to drop

- **Where / Problem / Fix:** `crates/atrium-daemon/src/lib.rs:997–1042`. A same-user process can chmod its unit folder to `0555` before startup, let it lose protection, then restore write permission and plant a unit. A non-writable directory can also contain writable unit files or drop-in directories, or be replaceable through a writable parent. `access()` additionally checks real credentials rather than effective credentials. Preserve protection wherever the user can modify existing contents, restore permissions, or replace an ancestor; use effective-credential checks, including ACLs. Add tests for these cases and changes after startup.

### 2. Major — UnitPath entries beyond 64 still lose protection

- **Where / Problem / Fix:** `crates/atrium-host/src/lifecycle.rs:786` and `crates/atrium-daemon/src/lib.rs:962`. `parse_unit_paths` discards entries beyond `UNIT_PATHS_MAX_PATHS` before `bound_unit_dirs` checks writability. A writable manager-only path at position 65 receives no protection. The twenty-folder test never reaches this limit. Ensure excess writable paths retain protection, and test a unit in the 65th path.

### 3. Major — Listing bounds omit ancestors and changes after startup

- **Where / Problem / Fix:** `crates/atrium-daemon/src/lib.rs:1044–1066`. Startup accounting lists only the unit folder or its deepest existing ancestor; the gate lists every ancestor. A small writable unit folder beneath a directory containing 17,000 entries can therefore still cause an `AnyTarget` gap for missing protected names and break ordinary writes. Likewise, padding a `Names` folder after startup bypasses the startup bound. Missing `Tree` folders beneath huge ancestors retain this failure, as the handoff acknowledges. Bound actual gate discovery without dropping protection, and test large ancestors, missing folders, and padding after startup.

### 4. Minor — Apostrophe quoting is unsupported by P1

- **Where / Problem / Fix:** `crates/atrium-agents/src/codex/tools.rs:215`. `posix_quote("it's")` emits `'it'\''s'`. P1’s `scan_unquoted_escape` marks `\'` as `UnsupportedQuoteOrEscape`, so the generated command becomes Unread despite valid POSIX syntax. The new test only compares strings. Use quoting accepted by P1, such as a double-quoted apostrophe between single-quoted segments, and test the resulting argv and outcomes through P1.

### 5. Minor — Cargo feature change exceeds owned paths

- **Where / Problem / Fix:** `crates/atrium-daemon/Cargo.toml:27`. Adding rustix’s `fs` feature is relevant to the implementation, but this manifest is outside the brief’s owned paths. Record authorization to expand ownership or remove the out-of-scope change.

## Checked and fine

- All 23 `protected_service_files` tests passed, including existing M1-61 cases and the new padded/excess-folder tests.
- Both new Codex array tests passed. Empty and mixed-type arrays become `Unknown`.
- Single quoting preserves spaces, newlines, backslashes, and empty arguments. Non-UTF-8 bytes cannot occur in a `serde_json::Value::String`.
- Normal same-credential `access()` honors group permissions and ACLs; root ownership alone does not cause rejection.
- The handoff explicitly qualifies old-code test evidence: daemon tests required the seam first; round 1b tests failed against round 1.
- The manifest is the sole changed path outside ownership. No contract changes or reviewer edits were made.