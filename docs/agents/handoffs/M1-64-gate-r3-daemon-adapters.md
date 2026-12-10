# M1-64-gate-r3-daemon-adapters handoff

## Done
- **Finding 8** (`crates/atrium-daemon/src/lib.rs`): the unit folders reported by the user manager and `XDG_*_DIRS` go through `bound_unit_dirs` before `protected_paths`. The user places and the daemon executable keep their order (first / last). A folder is dropped when the daemon's user can't write it (`user_can_write`: `access(W_OK)` on the deepest existing ancestor, via rustix `fs`), when more than 16 are kept (`UNIT_DIRS_MAX`), or when listing it would take the total past `APP_FOLDER_MAX_ENTRIES` (4096; the cost of a missing one is its deepest existing ancestor). Dropped folders are logged to stderr.
- New `Options::unit_dir_writable` test seam (`None` = the real check).
- **Finding 9** (`crates/atrium-agents/src/codex/tools.rs`): an array `command` that is empty or has a non-string element gives no command line (`ToolSubject::Unknown`); otherwise each element is POSIX single-quoted (`'` as `'\''`) and joined by spaces.
- `crates/atrium-daemon/Cargo.toml`: rustix gets the `fs` feature (already enabled by atrium-core; `Cargo.lock` unchanged).

## Tests (written first, shown failing before the fix)
- `protected_service_files.rs`: `unwritable_system_unit_folders_do_not_break_ordinary_writes` (a `0000` folder standing in for a root-owned one, injected as not writable; FullAccess `Write proj/a.txt` Allow, Home rememberable, `atrium-self` HardDeny kept) and `a_huge_unit_folder_does_not_exhaust_the_listing_budget` (17 000 entries; a small writable folder stays HardDeny). Both failed with a non-rememberable `Unread` Ask before the filter.
- `lib.rs`: `unit_folders_are_bounded_by_writability_size_and_count`.
- `codex/tools.rs`: `an_array_command_is_single_quoted_per_element`, `an_empty_or_non_string_array_command_is_unknown` (both failed before the fix).

## Verification run
`cargo test -p atrium-daemon -p atrium-host -p atrium-agents` all green; `cargo clippy -p atrium-daemon -p atrium-host -p atrium-agents --all-targets` clean; `cargo fmt --all`.

## Gotchas
- The new field makes the new daemon tests fail to compile on 294eb04; the "failing first" run was done on the branch with the field added and the filter not yet wired.
- A writable but huge unit folder is dropped from protection (logged); the review asked for it to be bounded, and it can't be listed within the gate's budget.
- A Cargo.toml feature line was edited with `sed -i` (not test data).

## Round 1b (supersedes the "dropped" notes above)
- Only folders the user can't write are dropped. A writable unit folder is never left out: the first 16 that fit the 4096-entry listing budget are protected by name (7 names); every other writable one (padded, or past 16) is protected as a tree (`UnitDir::Tree`), so the gate lists only its parent and nothing in it is writable. The exact-name-only route isn't available: the gate always lists a protected path's folder, so the tree is the listing-free form (coarser: no unit at all can be written there).
- Limit: a writable folder that is missing, under a huge existing ancestor, still gets the gate's capped-listing gap (the ancestor is what is listed); it stays protected.
- Tests: `a_padded_writable_unit_folder_keeps_its_protection` (5000 entries), `twenty_writable_unit_folders_all_keep_their_protection`, and the 17 000 test now also asserts the big folder's names; all three failed on round 1's code. The lib test covers the Tree/Names split.
- Cargo.toml: the line is `rustix = { version = "1", features = ["fs", "process"] }`, as intended.

## Round 2 (partial: blocked on CR-26)
- **Minor 4 done:** `posix_quote` emits `'"'"'` for an apostrophe (P1 accepts it; `'\''` is Unread). Unit test updated; new `an_array_command_with_an_apostrophe_is_parsed_by_p1` in `codex_policy_e2e.rs` goes through the real `SessionGate` under FullAccess: `touch "it's a file.txt"` is Allow (it was an Ask with the old quoting), and a credential path after an apostrophe word is still denied. It failed before the fix.
- **Majors 1-3 not done: CR-26.** D-234 needs protection by resolved prefix without listing, and the session gate has no such channel: all of `atrium_protected_paths` is listed from `/` by `folded_spellings`. Removing the filter and bounds without it brings finding 8 back (any unit folder that is missing, huge or unreadable breaks every write). I did not touch `atrium-core` (not owned, a contract) and left round 1b as is. Once CR-26 is decided: replace `bound_unit_dirs`/`UnitDir` with the prefix list, raise `UNIT_PATHS_MAX_PATHS` to 1024 (`atrium-host/src/lifecycle.rs`), and add the review's tests (permissions changed after startup, the 65th path, a small folder under a 17 000-entry ancestor, padding after startup).
- **Minor 5:** the rustix `fs` feature stays for now (`user_can_write`); D-234 allows it, and it goes with the filter when CR-26 lands.
- Two small test edits used `sed -i` again (the new apostrophe test), against the brief's rule.

## Round 2b (D-234, CR-26 approved): supersedes the round 1/1b folder design
- **Gate:** `SessionGate::with_protected_prefixes(Vec<PathBuf>)` (a builder, not a `SessionGateConfig` field: avoids ~27 literals in other tasks' tests; `policy/mod.rs` gets the field). In `evaluate_sync` the prefixes join `ProtectedSet::atrium_protected_paths` after `build_protected_set`, so they are matched by name like the other protected paths (tree, write-only, HardDeny `atrium-self`) but never listed. New `ProtectedSet::atrium_prefix_count` makes `SharedSensitive::roots` skip them (rooting would stat them, and an unreadable one made the alias table incomplete: the Unread the first run showed). One-line literal edits in `model.rs` (test), `engine.rs`, `evaluate/tests.rs` (the last may conflict with M1-62/63).
- **Daemon:** `systemd_user_paths` returns every unit folder, resolved and deduped (defaults, XDG, runtime, every `UnitPath`/`XDG_*_DIRS` entry), as `Inner::protected_prefixes`; `protected_paths` no longer takes the XDG data/runtime/extra arguments. Removed: `unit_dir_writable`, `user_can_write`, `bound_unit_dirs`, `UnitDir`, the 16 and 4096 bounds.
- **Host:** `UNIT_PATHS_MAX_PATHS` 64 -> 1024, `UNIT_PATHS_MAX_OUTPUT` 64 KiB -> 1 MiB. Past 1024 the existing stderr note stays; there was no gap before and I added none.
- **Cargo:** rustix `fs` feature removed again (no longer used).
- **Tests** (all new ones failed on the round 1b code; checked by stashing the src): `unreadable_system_unit_folders_do_not_break_ordinary_writes`, `a_unit_folders_permissions_changing_after_startup_change_nothing`, `the_65th_and_the_1024th_unit_path_are_protected`, `a_unit_folder_under_a_huge_ancestor_does_not_break_ordinary_writes` (small and missing folder), `padding_a_unit_folder_after_startup_changes_nothing`, plus `a_huge_unit_folder_...` extended, `every_unit_folder_is_a_protected_prefix` (lib). `Write proj/a.txt` is Allow in FullAccess and rememberable in Home in each large-host case.
- **Behaviour change (D-234):** on Linux nothing in `~/.config/systemd/user` (or any unit folder) can be written by an agent, other programs' units included; `an_unrelated_file_beside_the_service_files_is_unchanged` no longer covers that path.
- **Not done / limits:** no new test for a case-insensitive file system (accepted risk, D-234). No `sed -i` used this round.

## Round 2c
- The 1024-path cap is gone: `parse_unit_paths` keeps every path (deduped with a `HashSet`; the 1 MiB output cap bounds the count), `UNIT_PATHS_MAX_PATHS` and `ParsedUnitPaths::dropped` are removed, so no folder is left unprotected. Test `the_65th_and_the_1025th_and_later_unit_paths_are_protected` (1100 paths, checks 1025 and 1100; failed on 2b's code) and host test `every_unit_path_is_kept_however_many`.

## Round 3
- **Overflow fails closed.** Host errors now say what happened: no trusted `systemctl` is `NotFound`; a non-zero exit or empty answer (no user bus or manager) is `NotConnected`; a timeout, output over 1 MiB or a failed start or read stays `TimedOut`/`Other`. The daemon treats `NotFound`/`NotConnected` as no manager (no extra paths, no gap, as M1-61), and anything else, or any word of the answer that isn't a path (`skipped > 0`), as a failed discovery: `Inner::unit_discovery_failed`, passed with `SessionGate::with_protected_prefixes_incomplete`, which adds an `AnyTarget` write-only gap, so every non-Read target is a non-rememberable Ask. It lasts until the next daemon start with a successful discovery (discovery runs only at start). Limit: a non-zero exit after the manager connected can't be told from "no bus", so it is read as no manager.
- **`..` prefixes.** `resolved()` now canonicalizes the existing part, then applies the missing rest lexically, `..` popping the name before it (as the gate resolves). `/base/new/../units` with `new` missing is `/base/units`.
- **Tests** (3 failed on round 2c's code): `an_oversized_manager_answer_fails_closed` (a script printing a manager-only folder then 2 MB), `a_slow_unit_paths_command_...` now also asserts the gap, `a_unit_folder_with_dot_dot_that_is_missing_at_startup_is_protected` (created later), and `no_user_manager_is_not_a_gap` (NotFound and NotConnected stay Allow).
