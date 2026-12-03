# M1-53 review, round 2 (Sonnet)

Reviewer: Claude Sonnet 5.5, read-only: the rework `a2ce4b76..HEAD` (`6cd72ac4`, `14ab05f1`, `0f45fddc`, `5bf68ba1`, `322240f2`, `8bb574eb`) and the whole diff from `54a47d1d` again. Verification on a merge with `dev` passed first: fmt, clippy, protocol, `cargo test --workspace` 1213 passed / 0 failed (every new macOS test green), app checks, the M1 demo 27/27.

**Verdict: approve.** No findings. All five round 1 findings are fixed; nothing new.

## Notes for the orchestrator
1. **Record the app-protection rule** in `decisions.md`: a missing app beside the daemon is protected when its folder holds at most 4,096 entries, and left out beyond that. The gap is only for a daemon in a huge folder (`target/debug/deps`-style test layouts, where nothing launches an `atrium`); a dev `target/debug` stays protected. A small folder can still give an `AnyTarget` gap if other large ancestors use up the aggregate listing budget: the core-side class from round 1's note 1; scoping that gap to the parent folder's identity (M1-52's area) would remove the need for the heuristic.
2. The worker's doc-only edit to `atrium-host/src/peer.rs` was asked for (outside its paths, harmless). Contract `m1.md` §4 lines 70-71 still need the same D-200 qualifier.
3. Contract §13 and the JSONL `agent` key: still to record (§13 or `decisions.md`).
4. `APP_FOLDER_MAX_ENTRIES` is `pub` at the crate root though only the crate's unit test uses it; `pub(crate)` would do.
5. **Linux-only tests compiled by reading, not run:** `the_unit_drop_in_folder_is_hard_denied_under_full_access` / `_under_home`, `the_service_files_follow_the_xdg_config_home_option`, and the Linux branches of the lib and lifecycle tests. They rely on the gate treating `rm -rf <drop-in folder>` as an `atrium-self` HardDeny.

## Checked and fine
- **Finding 1 (drop-in folder):**
  - `drop_in_dir` is `<user_dir>/atriumd.service.d` on Linux and `None` on macOS; it's protected as a tree whether or not it exists, in both config spellings.
  - Keeping the user's own drop-ins on removal is right (tested).
  - The Linux daemon tests cover the missing, unit-installed and drop-in-present states, all write forms, both spellings and `rm -rf`; read for compile errors, they line up.
- **Finding 2 (bounded read):**
  - At most `limit + 1` entries, once at start; an unreadable folder counts as large (the safe direction).
  - The boundary is unit-tested.
  - The daemon test covers a missing app in a small folder (HardDeny, approvals stay rememberable), and the 17,000-entry case still passes.
- **Finding 3 (XDG seam):** the default reads the environment; every test `Options` builder (`Rig::options()`, both `crash_child` builders) sets `None`; pinned by a test; the Linux test covers both spellings.
- **Finding 4 (bound test):** a real bound (`max_refusals = 2`, two waiting app connections hold permits, a third is closed at once unanswered, both waiters get `Welcome{App}`); low flakiness (greeted holders don't expire; the waiters' `Hello` deadline starts at their place).
- **Finding 5:** the `Fixed` doc and `peer.rs` say no release identity until M8 (D-200).
- Round 1's other conclusions (m4, m5, m7, m8, M4's comment, M1's service files) still hold.
