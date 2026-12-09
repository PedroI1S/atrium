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
