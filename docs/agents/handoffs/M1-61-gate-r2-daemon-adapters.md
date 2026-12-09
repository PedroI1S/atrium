# M1-61-gate-r2-daemon-adapters handoff

## Done
- **Finding 9:** `protected_paths` (`crates/atrium-daemon/src/lib.rs`) gains `systemd_user_paths`, listed before the daemon's folder: `<config>/systemd/user/service.d` (the `XDG_CONFIG_HOME` one and `~/.config`), and `atriumd.service`, `atriumd.service.d`, `service.d` under `<XDG_DATA_HOME or ~/.local/share>/systemd/user` (the default place stays protected when the variable names another) and `$XDG_RUNTIME_DIR/systemd/user`. Linux only. New `Options::xdg_data_home` and `Options::xdg_runtime_dir`, read from the environment by `Options::new`.
- **Finding 10:** `codex/settings.rs`: unreadable plugin `hooks.json` gives `ExternalHooks`; per-entry `read_dir` errors in `rules/` (sets `exec_rules`) and `plugins/` (`ExternalHooks`) fail closed; `rules/` and `plugins/` of every project layer are inspected and the dir lists are deduplicated (Home thread read once).
- **Astra 1:** the demo's "Always" step uses `touch /tmp/atrium-live-demo-always.txt`.

## Tests (new; fail on the branch point)
- `protected_service_files.rs`: `the_other_systemd_user_places_are_hard_denied_under_full_access`, `the_default_systemd_user_places_are_hard_denied_under_full_access`, `the_systemd_user_places_stay_rememberable_beside_a_large_daemon_folder` (the first two don't compile/pass without the new options and paths).
- `settings.rs`: `an_unreadable_plugin_hooks_file_downgrades`, `rules_and_plugins_are_read_once_for_a_home_thread`, `project_layers_rules_and_plugins_are_inspected`.
- A per-entry `read_dir` error is not unit-tested (can't be provoked portably).

## Gotchas
- `tests/common/mod.rs` (not owned) still leaves the rig's `xdg_data_home` and `xdg_runtime_dir` to the runner's environment; the new tests set them in `boot`. Harmless (extra protection only); a follow-up could set them to `None` in `Rig::options`.
- `protected_paths` now takes two more parameters.

## Run
`env CARGO_TARGET_DIR=/home/rodrigo/.t61 cargo test -p atrium-daemon -p atrium-host -p atrium-agents`

## Round 2 (coordinator's gaps)
- **Tests fail without the fix (verified):** with `883f5da`'s non-test `settings.rs` plus the new tests, `an_unreadable_plugin_hooks_file_downgrades`, `project_layers_rules_and_plugins_are_inspected` and `rules_and_plugins_are_read_once_for_a_home_thread` FAILED (15 passed, 3 failed). With `systemd_user_paths` disabled (fields kept), the 3 new `protected_service_files` tests FAILED (11 passed, 3 failed). Both restored afterwards.
- **Per-entry error:** entry handling split into `rules_from_entries` / `plugins_from_entries` over `io::Result<PathBuf>` items; `a_folder_entry_that_errors_fails_closed` feeds them an `Err`. It can't run on the old code (the seam is new), so it has no before-failure.
- `cargo test -p atrium-agents` (whole crate): all pass. clippy, fmt clean.

## Round 2 (Codex round 1: 1 major, 1 nit)
- **Major:** `systemd_user_paths` now covers every user-writable `--user` search place that `systemd.unit(5)` (read from `/usr/share/man/man5/systemd.unit.5.gz`) names: `user` and `user.control` under the config home (set and default), `user` under the data home (set and default), and `user`, `user.control`, `transient`, `generator`, `generator.early`, `generator.late` under `$XDG_RUNTIME_DIR/systemd`. In each: `atriumd.service`, `.service.d`, `service.d`, `.service.wants`, `.service.requires` and `default.target.wants/atriumd.service`. All before the daemon folder. Not covered: `/etc`, `/run/systemd/user`, `/usr/*` (not the user's to write) and `$XDG_CONFIG_DIRS`/`$XDG_DATA_DIRS` entries (default system folders; the daemon doesn't read those variables). Other targets' `.wants` links to `atriumd.service` can't be enumerated.
- **Tests:** `every_user_unit_search_place_is_hard_denied_under_full_access` and `the_user_unit_search_places_stay_rememberable_beside_a_large_daemon_folder` FAILED with the previous `systemd_user_paths` and pass now (16/16 in the file).
- **Nit:** the `inspect` doc comment now describes inspecting every project layer.

## Round 3 (Codex round 2: 2 majors)
- **Manager's real search path:** `atrium_host::lifecycle` gains `run_systemd_analyze_unit_paths` (2 s timeout then kill, 64 KiB output cap) and `parse_unit_paths` (absolute lines only, at most 64, each at most 4096 bytes). `Options::unit_paths_runner` (injectable; `Options::new` runs the real command on Linux) is called at start through `spawn_blocking`; on failure the daemon logs to stderr and keeps the defaults. `extra_unit_dirs` unions the manager's paths with `systemd/user` under the daemon's `XDG_CONFIG_DIRS`/`XDG_DATA_DIRS` (new `Options` fields; the XDG defaults `/etc/xdg`, `/usr/local/share:/usr/share` when unset). All are protected like the other unit folders, before the daemon folder. Root-owned ones too.
- **`.upholds/`:** `atriumd.service.upholds` added next to `.wants`/`.requires` in every location.
- **Tests:** `the_user_managers_own_unit_paths_are_hard_denied_under_full_access` (fake runner answer plus the XDG dirs) and `every_user_unit_search_place_...` (upholds) FAILED with the extra-dirs line and the upholds entry removed (16 passed, 2 failed); all pass now (18/18 in the file). `a_failing_unit_paths_command_keeps_the_defaults` and a `parse_unit_paths` unit test in atrium-host cover the failure and bounds. The timeout kill path is not tested.
- **Gotcha:** the rig (`tests/common/mod.rs`, not owned) uses `Options::new`, so every daemon test runs the real `systemctl` at start (a few ms). One `socket` test failed once in a full run (the daemon failed to start in `Rig::boot`); it passed in 4 re-runs, including a full second run. Not reproduced, cause unknown.
- **Run:** `cargo test -p atrium-daemon -p atrium-host`: 185 passed, 0 failed (second run); clippy and fmt clean.

### Round 3 follow-ups (hermetic rig, timeout)
- **Hermetic:** `tests/common/mod.rs` (`Rig::options`) and `tests/recovery.rs` set `unit_paths_runner` to a fake returning nothing, so the defaults apply. The one test that runs the real command is `the_real_systemd_analyze_lists_absolute_unit_paths` (atrium-host; it skips with a message when the command can't run).
- **Timeout:** `run_unit_paths_command(program, args, timeout)` is the seam. `a_unit_paths_command_that_outlasts_the_timeout_is_killed` (host) uses a temp script that writes its pid and `exec sleep 30`: the call returns `TimedOut` in under 2 s and `/proc/<pid>` is gone. `a_slow_unit_paths_command_does_not_hold_the_daemon_up` (daemon) boots with that slow command at a 300 ms timeout: it starts within 5 s and the default drop-in path is still HardDeny `atrium-self`.
- **Flake:** `socket` ran 10 times with the hermetic rig: 10/10 passed. The earlier one-off `a_role_is_granted_or_the_connection_is_refused` failure did not recur; cause still unknown (possibly the known timing flake, `m1-must-fix.md` N22, not checked). Full `cargo test -p atrium-daemon -p atrium-host`: 188 passed, 0 failed.

## Round 4 (Codex round 3: 3 majors in the startup query)
- **1. The running manager:** the query is now `systemctl --user show -p UnitPath --value` (`run_systemctl_unit_paths`, `query_unit_paths` in `atrium-host/src/lifecycle.rs`). Non-zero exit, empty output, no trusted `systemctl` or a timeout is an error: the daemon logs it and keeps the defaults. `parse_unit_paths` now returns `ParsedUnitPaths { paths, skipped }`: systemd prints the paths space-separated and unquoted (checked on this machine), so a path with a space can't be told from two paths. A non-absolute token is joined to the previous path with a space; both the pieces and the joined path are protected. `\xNN` escapes are decoded. Tokens that give no absolute path are skipped and counted, and the daemon logs the count. The union with the defaults and the daemon's `XDG_*_DIRS` is unchanged.
- **2. Trusted executable:** `trusted_executable` takes the first of `/usr/bin/systemctl`, `/bin/systemctl` that is a regular file, owned by uid 0, with no group/world write bit. Never `PATH`. Tests: `only_a_root_owned_executable_is_trusted` (a user-owned script is refused, through the injectable candidate list; the user-owned check is skipped when run as root) and `a_systemctl_earlier_in_path_is_never_run` (a fake `systemctl` first in `PATH` leaves its marker file absent; it edits `PATH` with `set_var`, keeping the original entries).
- **3. One deadline:** `run_unit_paths_command` spawns in its own process group, reads stdout in a thread through a channel with `recv_timeout` against the same deadline, waits for the exit under it too, and on timeout, read error, excess output (over 64 KiB) kills the group with `libc::killpg` and reaps the child. The reader is never joined. Tests: `a_descendant_holding_stdout_does_not_hold_the_query_up` (parent exits, `sleep 30 &` holds stdout: `TimedOut` in under 2 s, the descendant is gone), the earlier direct-child timeout test, `a_unit_paths_command_returns_its_output_or_an_error` (non-zero exit, endless output).
- I did not run the new descendant test against the round 3 code; by reading it, the `join()` there waits for the descendant (30 s).
- The rig stays hermetic (fake runner). One test runs the real `systemctl` (host crate; skips when it can't).
- `cargo test -p atrium-daemon -p atrium-host`: 193 passed, 0 failed; fmt and clippy clean.
