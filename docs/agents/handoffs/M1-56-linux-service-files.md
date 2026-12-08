# M1-56 handoff: an ordinary write stays a rememberable ask on Linux once the service files exist

Worker: Claude Opus 5.5 · Branch `agent/opus/M1-56-linux-service-files` (from `dev` @ `efef186`) · Status: **done in the daemon's paths; the rest of the same class needs M1-52's paths (below)**

## Commits

| Item | Commit |
|---|---|
| Fix and regression tests | `470ff14` M1-56: list the daemon's folder last so it can't starve the service files |
| This handoff | the commit after it |

## Root cause (with evidence)

**Not the symlink.** On Linux, `protected_service_files::an_ordinary_approval_stays_rememberable_with_the_new_protected_paths` went Unread because the daemon's folder used up the gate's listing budget before the service files' folders were listed.

How it happens:
1. The gate rebuilds the protected set on every check (`build_protected_set`, core `v4/paths/sensitive.rs`). Step 5 handles `atrium_protected_paths` in the order the daemon gives them.
2. Each path's spellings are found by listing every folder on its way (`Collector::folded_spellings`). All these listings share one budget per build: `listing_caps`, `FS_MAX_ENTRIES_READ` = 16,384 entries.
3. `FsCaps::charge_entries_read` sets the remaining count to 0 once a listing hits the cap. After that, every folder the build hasn't listed yet fails with `WalkCapReached`. Even an empty folder fails, because the end-of-folder read is charged too.
4. M1-53 put the service files **after** the daemon in `protected_paths` (before M1-53, the daemon was last). In the test, the daemon's folder has 17,000 entries, so listing it used up the budget.
5. Once the files were installed, `~/.config` existed and was listed for the first time after the budget was gone. Its listing was capped. The drop-in folder `atriumd.service.d` is never created by an install, so it was a missing root under a capped listing. A missing root has no identity, so the gap's scope is `AnyTarget` (D-145 rule 4). `gap_applies` therefore applied it to every write, and every write went Unread and non-rememberable.
6. Before the install, `~/.config` wasn't in the home listing (which was cached from step 1). The walk stopped there with no gap, which is why the first assertion passed.

**Why macOS passed.** In the test home there was no `~/Library` before the install, and after it the plist exists, so the gap was `Through(plist id)`. A real Mac home always has `~/Library/LaunchAgents`. The cause is the same there whenever the plist is missing and the daemon's folder is large.

**Narrowing runs.** I ran a scratch test through a real daemon and gate in Home: `touch proj/notes.txt` before and after the setup step, against the unfixed `dev` code. The scratch file was deleted afterwards.

| Daemon folder | Set up after start | Result |
|---|---|---|
| 17,000 | empty `~/.config/systemd/user` only (no files, no link) | **Unread**, not rememberable |
| 17,000 | the unit file only (no link) | **Unread** |
| 17,000 | the unit, the link, **and** an `atriumd.service.d` folder | rememberable |
| few | the unit and the link | rememberable |
| 17,000 | empty `~/.cargo` | **Unread** (the residual class below) |

What this shows:
- A plain folder with no link is enough to trigger it.
- Creating the missing drop-in folder makes it go away.
- A small daemon folder never triggers it.
- `Bash` and `Write` go through the same protected set.

After the fix, the first four rows are rememberable and the `~/.cargo` row is still Unread.

## The fix (`crates/atrium-daemon/src/lib.rs`, `protected_paths`)

The runtime and data folders come first, then the service files (both `XDG_CONFIG_HOME` places), and **the app and the daemon last**. The doc comment says why the order matters.

This keeps every protection:
- The set of paths is unchanged. Only the order changed.
- The daemon's own capped listing still gives `Through(daemon id)`, and the app's gives `Through(app id)`.
- Hits on the service files come from their names and identities, not from the budget.

## Tests (contract sections they check)

- **New:** `tests/protected_service_files.rs::a_service_files_folder_without_them_stays_rememberable_beside_a_large_daemon_folder`, for Linux and macOS (not gated). This is the cause itself:
  - Setup: a daemon folder of 17,000 entries, and the service files' folders existing with another program's file in each but no service file.
  - Home: `touch proj/notes.txt` and a `Write` of `~/proj/a.txt` ask **rememberable** with `unread: None` (`m1.md` §5 "Remember", §9 Home; rev 4 §1 and §2: Clear in Home is the preset's Ask).
  - Home and FullAccess: every write form of each service file (absolute and `~`) is HardDeny `atrium-self` (`m1.md` §9 "Atrium's own paths … service units … never written"; rev 4 §1 step 2).
  - I checked that it **fails without the fix** (`lib.rs` stashed): it panicked at `:310`, not rememberable.
- **New unit test:** `lib.rs::protected_paths_put_the_app_and_the_daemon_last`, with and without `XDG_CONFIG_HOME`.
- **Unchanged and passing:** the rest of `protected_service_files.rs`:
  - service files denied before and after they exist, through the link and the target, under Home and FullAccess;
  - the drop-in folder;
  - the `XDG_CONFIG_HOME` option;
  - an unrelated file beside the service files;
  - the app.

## Results (on rodrigo's WSL2 Linux, Rust 1.99.1, `CARGO_TARGET_DIR=/home/rodrigo/.t56`)

- `cargo fmt --all -- --check`: clean.
- `cargo clippy -p atrium-daemon --tests -- -D warnings`: clean.
- `cargo test -p atrium-daemon`: every suite `ok`, 0 failed. That includes `protected_service_files` 11/11 (was 9/10 on `dev`) and lib unit tests 33/33.
- Not run: the workspace, and macOS. The new test isn't `cfg`-gated; on macOS it covers `~/Library/LaunchAgents`.

## Needs M1-52's paths

**The case.** The same class is still open for roots the gate handles *after* step 5. Step 6, the credential stores that ask (`ASK_FILES`, `ASK_TREES`, `ASK_NAME_PREFIXES`), runs after the daemon's folder has used up the budget. So a missing store under an existing folder that no earlier step listed (for example an existing `~/.cargo` without `credentials.toml`, which is common on a Rust machine) gets an `AnyTarget` gap. Then every call is Unread.
- It shows only when the daemon's folder is past 16,384 entries. That is the daemon tests' default layout (`current_exe()` in `target/debug/deps`). A bundled app or a `target/debug` daemon doesn't hit it.
- It came before M1-53: the daemon was already in the set.
- Repro: the table's last row.

**The change** (`crates/atrium-core/src/policy/v4/paths/sensitive.rs`, `build_protected_set`). Minimal, with no semantic change: move step 5 (Atrium protected paths) to the end, after step 6. Together with this task's order, the daemon's folder is then the last listing of the build.

```diff
-    // 5. Atrium protected paths: write-only.
-    for d in &atrium_protected_paths {
-        for p in c.folded_spellings(d, true, caps, budget)? {
-            c.record_tree(&p, ListKind::WriteOnly, "atrium-self", caps, budget)?;
-        }
-    }
-
     // 6. Credential stores that ask (CR-12 + CR-17).
     ...   (ASK_FILES, ASK_TREES, ASK_NAME_PREFIXES unchanged)
+
+    // 5, last: Atrium protected paths, write-only. Last because the
+    // daemon's folder (last in the daemon's list, M1-56) may be past the
+    // build's aggregate `listing_caps`; any folder first listed after it
+    // fails, and a root missing there is an `AnyTarget` gap.
+    for d in &atrium_protected_paths {
+        for p in c.folded_spellings(d, true, caps, budget)? {
+            c.record_tree(&p, ListKind::WriteOnly, "atrium-self", caps, budget)?;
+        }
+    }
```

**The general fix** (the class from M1-53 round 1, note 1, which needs a D-145 rule 4 amendment). In `Collector::folded_spellings`, when a listing is capped and the configured spelling doesn't exist, scope the gap `Through(identity of the folder whose listing was capped)`, one gap per capped frontier folder, instead of `AnyTarget`. Keep `AnyTarget` for `~/.ssh` and when that folder can't be stat'ed. Every spelling the listing could have shown is under that folder, so the scope is sound. This also covers huge homes, huge `$TMPDIR`s and similar folders, not only the daemon's.

**A test for it** (in the daemon's suite, which is my path: add it once the core change lands). It is a copy of `a_service_files_folder_without_them_stays_rememberable_beside_a_large_daemon_folder` with Home only, where the setup creates `home.join(".cargo")` (empty) instead of the service files' folders. Then `assert_rememberable(&script, &home, ".cargo without credentials")` must pass. Today it fails with `unread: Some(Unread)`.

## Gotchas

- Every daemon test whose `daemon_executable` defaults to `current_exe()` lists all of `target/debug/deps` (here hundreds of thousands of entries) on **every** gate check. That is slow, and it is why this class shows up in tests and not in real installs.
- `FsCaps::charge_entries_read` zeroes the remaining count when it fails. So one oversized folder affects every later listing in the build, not only its own.

## For the orchestrator to run

```
env CARGO_TARGET_DIR=/home/rodrigo/.t56 CARGO_BUILD_JOBS=8 cargo test -p atrium-daemon
env CARGO_TARGET_DIR=/home/rodrigo/.t56 CARGO_BUILD_JOBS=8 cargo test -p atrium-daemon --test protected_service_files
```

Also run on macOS (Pedro): the new test there covers `~/Library/LaunchAgents` without the plist.

## Change requests

None. No contract was touched.
