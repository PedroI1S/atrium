# M1-54 handoff: the adapter findings of the M1 gate (M2, M3, m2, m3, m9)

Worker: Claude Opus 5.5 · Branch `agent/opus/M1-54-gate-adapters` (from `dev` @ `54a47d1d`) · Findings: `docs/agents/reviews/M1-gate-findings.md` (Neon 6–9, Opus 2.4)

Status: **done**. I ran only `cargo fmt --all`, `cargo check --workspace --tests` and `cargo clippy -p atrium-agents --tests --examples -- -D warnings`, all clean (no warnings), with `CARGO_TARGET_DIR=/Users/pedro/atrium-wt/.target-workers`. I ran no tests and never ran `claude` or `codex` (D-123). No recorded `.jsonl` was edited. I read Codex's public documentation (hooks page, configuration reference, MCP page) for the shapes and locations below.

## Commits

| Item | Commit |
|---|---|
| M2 | `7c6c3f89` Codex hooks inspection fails closed, reads system and project layers, refreshes per turn |
| M3 | `94c0a183` Codex MCP env values go through the child's environment, not argv |
| m2 | `cec3409f` Claude reads a Home thread's `settings.local.json` and records unreadable managed settings |
| m3 | `93fb624f` Claude's temp MCP folder is created non-recursively under a fresh name |
| m9 | `eaceb32f` a Claude session that fails before it starts ends with Claude's own message |

## M2: Codex hooks inspection and refresh (Neon 6)

**Cause.** `inspect_hooks_file` pushed `inspected: true` for any JSON and only added `ExternalHooks` for `{"hooks": {event: [non-empty array]}}`; other shapes passed as clean. `/etc/codex/hooks.json` wasn't read, `/etc/codex` was hard-coded, and `codex/adapter.rs` never re-inspected after the start.

**Fix (`codex/settings.rs`).**
- Only the documented shape counts as understood (`hook_handlers`): a top-level object with an optional `description` string and an optional `hooks` object; each event an array of matcher groups; each group an object with a `hooks` array and a string or absent `matcher`; each handler an object. Source: Codex's hooks documentation, "Config shape", and the shape `codex-record` wrote for `x3-hooks` (`prepare_probe_codex_home`). Empty forms (`{}`, `{"hooks":{}}`, an empty event or group) are inspected and clean.
- Any other shape, a parse error, or a read error (other than not found) gives `inspected: false` **and** an `ExternalHooks` reason, so `coverage_for` makes the gated classes Unknown (`x3-hooks`).
- **System folder seam:** `InspectInput::system_dir` and `CodexOptions::system_dir` (`None` = `DEFAULT_SYSTEM_DIR`, `/etc/codex`). `config.toml`, `rules/` and now `hooks.json` and `requirements.toml` are read from it. Every Codex test in this crate (`codex_adapter`, `codex_live_fixes`, `codex_policy_e2e`, `gate_withdraw`, `M1-28-followups`, the settings unit tests) now points it at a temp folder, so none reads the real `/etc/codex`.
- **Locations added, and why** (Codex's hooks documentation, "Where Codex looks for hooks"):
  - `/etc/codex/hooks.json` (system scope, macOS and Linux).
  - `/etc/codex/requirements.toml`: "Managed hooks in local Codex" are declared under `[hooks]` there. It is a `ManagedPolicy` source; a non-empty `[hooks]` or `[features].hooks = true` adds `ExternalHooks`. It is not used for profiles or plugins.
  - **Every ancestor's `.codex/config.toml` and `.codex/hooks.json`:** "Codex checks `.codex` directories from the project root to the working directory". Atrium doesn't know Codex's project root or which projects are trusted, so it reads all ancestors (fail closed: at worst it lists a file Codex would skip). They are ordered outermost first, so the cwd's own `profile` still wins. The user folder is never read again as a project layer (a Home thread's `~/.codex`).
  - **A linked Git worktree's main checkout:** "In a linked Git worktree, a project layer can read hooks from the corresponding directory in the main checkout." `linked_worktree` follows the worktree's `.git` file (`gitdir:`) and `commondir` (git's `gitrepository-layout`), and each corresponding `.codex` of the main checkout is read just before the worktree's own.
  - `rules/` and `plugins/` are still read only from the cwd's `.codex` (and the system and user folders). I found no documentation that Codex reads them from other layers.
- **Refresh (`codex/adapter.rs`):** `dispatch_next` calls the new `refresh_enforcement` before writing each `turn/start`, as Claude's adapter does. It rebuilds the descriptor (keeping `gate_failed`) and feeds `AdapterInput::Enforcement` when it changed, so `EnforcementChanged` comes before that turn's `TurnStarted` (the normalizer emits `TurnStarted` from the `turn/start` stdin line). `mark_gate_failed` uses the same function.

**Tests.**
- `codex::settings::tests` (lib): `hooks_file_adds_external_hooks_reason` (now the probe's shape: inspected, ExternalHooks, gated classes Unknown), `documented_hooks_shapes_without_handlers_are_inspected_and_clean` (includes the documentation's own example with `mcp_tool`, matchers and optional fields), `hooks_in_a_shape_atrium_does_not_parse_downgrade` (array-shaped, a non-array handler, top-level event keys and 12 more), `an_unreadable_hooks_file_downgrades` (a folder at the path; a `0000` file, skipped as root), `the_system_hooks_file_and_requirements_are_read`, `hooks_in_a_parent_folders_codex_layer_are_read`, `the_user_folder_is_not_read_again_as_a_project_layer`, `a_linked_worktree_reads_the_main_checkouts_hooks`; `missing_configs_produce_empty_inspection` now asserts nothing at all is found.
- `tests/codex_live_fixes.rs` (through `CodexAdapter::probe`): `probe_with_hooks_in_a_shape_atrium_does_not_parse_leaves_gating_unverified` (array-shaped and non-array-handler, Ask and ReadOnly), `probe_with_an_unreadable_hooks_file_leaves_gating_unverified`, `probe_reads_the_system_hooks_file` (via the seam).
- `tests/codex_adapter.rs`: `a_hooks_file_added_between_turns_is_reported_before_the_next_turn` (codex-fake, two turns; asserts `EnforcementChanged` with `ExternalHooks` before the second `TurnStarted`, level Partial).

## M3: MCP secrets on Codex's command line (Neon 7)

**Cause.** `append_mcp_overrides` put `-c mcp_servers.<name>.env={ "K" = "value" }` in argv, which `ps` shows to every local user.

**Path taken: names on the command line, values in the child's environment.** Codex's configuration reference documents `mcp_servers.<id>.env_vars` ("Additional environment variables to whitelist for an MCP stdio server"; string entries default to `source = "local"`), and its MCP page shows `env_vars = ["LOCAL_TOKEN"]` forwarding a variable from Codex's environment. So the refusal path wasn't needed. I could not dump the schema of the local CLI (that runs `codex`); the orchestrator may want to confirm `env_vars` with `codex-record --dump-schema` or a live MCP run.
- `append_mcp_overrides` now writes `-c mcp_servers.<name>.env_vars=["A", "B"]` (sorted, deduplicated), never a value.
- New `pub fn codex::process_env(&SessionConfig)` returns the pairs, and `start_session` sets them on the Codex child after `config.env`.
- A variable reaches the server under its own name, so the start is refused with `AdapterError::Unsupported` (before anything is spawned) when two servers, or one server twice, give the same name different values, or when `config.env` already has the name with another value. A name that isn't `[A-Za-z_][A-Za-z0-9_]*` is refused too. No value appears in these errors.
- `args` stay on the command line: Codex takes per-session MCP servers only through `-c` overrides, and I found no per-session config file. `McpServer` now has a doc comment saying `args` must not hold secrets and how `env` reaches each provider.
- **Known effect, for the reviewer:** the values are now in Codex's own environment (readable only by the same user, unlike argv). Codex itself, and the commands it runs as its `shell_environment_policy` allows, can see them. I didn't override that policy: a `-c shell_environment_policy.exclude=[…]` would replace the user's own list. This is documented on `McpServer`.
- `examples/codex-fake.rs`: `FAKE_AUDIT_ENV=A,B` records those variables' values in `audit.json` (`env`), so a test can see what the child received.

**Tests (`tests/codex_adapter.rs`).** `mcp_env_values_never_reach_the_codex_argv` (the review's case: no value and no `.env=` in `process_args`, the exact `env_vars` arguments, `process_env`'s pairs); `config_becomes_cli_arguments_and_thread_params` (now also: the `env_vars` argument, no `secret` in the fake's argv, and `API_KEY=secret` in the fake's environment); `conflicting_mcp_env_values_or_bad_names_refuse_the_start` (six refusals, nothing spawned, no value in the message; the same value twice is fine).

## m2: Claude settings for Home threads (Neon 8)

**Cause.** The walk over the cwd's parents did `continue` when `<dir>/.claude` was the user folder, skipping its `settings.local.json` too. `default_managed` and the MDM plist ignored every read error.

**Fix (`claude/settings.rs`).**
- In the user folder only the project `settings.json` is skipped, and only when the `user` source is wanted (it was read as the user's). `settings.local.json` is read there as the local settings. With `--setting-sources project,local` the home folder's `settings.json` is still read, as the project's.
- Managed folders: `default_managed` now lists the two files and the two `managed-settings.d` folders; a managed path whose name ends in `.d` is a folder whose `*.json` files are read (`managed_folder`). That also works through the existing seam (`InspectInput::managed`). A folder that exists but can't be listed, or has an entry that can't be read, is a `ManagedPolicy` source with `inspected: false`; a missing one is ignored.
- MDM plist (`mdm_plist`, macOS only outside tests): listed whenever it exists; if it can't be read, with no hash. Still `inspected: false` either way.

**Tests (`claude::settings::tests`, temp home only).** `a_home_threads_local_settings_are_read_once` (hooks only in `~/.claude/settings.local.json` → two `ExternalHooks` reasons and Partial; each file listed once), `managed_settings_folders_are_read_and_an_unreadable_one_is_not_inspected` (sorted `*.json`, missing folder ignored, a non-folder at the path, a `0000` folder skipped as root → `inspected: false`, Partial), `an_mdm_plist_is_listed_even_when_it_cannot_be_read`.

## m3: Claude's temporary MCP folder (Neon 9)

**Cause.** `private_dir` used `DirBuilder::recursive(true)`, which accepts an existing folder at the path.

**Fix (`claude/adapter.rs`).** `create_private_dir(base, names)` creates each candidate non-recursively with mode `0700`. A name that exists (folder, file or symlink) fails with `AlreadyExists` and the next name is tried (16 names, each with the pid, a counter and the time). The new folder must be a real folder; its mode is forced to exactly `0700` and checked. `write_private` then creates `mcp.json` with `create_new` and `0600`, and refuses to write (removing the empty file) unless the folder is owned by the user who owns that new file and is closed to group and others. I didn't move it under Atrium's runtime folder: the adapter isn't given that path, and adding it would need the daemon to pass it.

**Test.** `claude::adapter::tests::a_folder_already_at_the_chosen_path_is_never_reused`: an open `0777` folder with a planted `mcp.json`, a symlink and a plain file at the first names; the fourth name is used with `0700`; nothing taken is touched; only taken names → `AlreadyExists`; `write_private` refuses the open folder.

## m9: an expired or missing Claude login shows only "provider error" (Opus 2.4)

**Cause.** `finish_session` set `reason: "provider error"` whenever the session failed before starting, although the provider's message was kept in `pre_error`.

**Fix (`claude/normalizer.rs`).** The reason is now `diag_line(pre_error)`: control characters become spaces and it is cut to `MAX_DIAGNOSTIC_LINE_BYTES`, as the normalizer does for every diagnostic line. It falls back to "provider error" only if there is no message. No text matching for login errors (none is recorded). Codex's normalizer is unchanged (not in this finding).

**Tests.**
- `fixtures/agents/claude/startup-error.events.json`: the golden `session_ended.reason` is now the recorded text (the recording's `result` and synthetic assistant message, which are identical). It is an expected-events file, not a recording.
- `tests/claude_golden.rs::startup_error_is_a_pre_session_failure` now reads the error `result` from `startup-error.jsonl` and asserts the reason equals it.
- `tests/claude_normalizer.rs`: `a_failed_start_puts_its_diagnostics_in_error_details` (reason is the input's message, was "provider error"), `a_start_that_fails_with_a_result_error_uses_its_message` (reason `Invalid API key`), new `a_pre_session_end_reason_is_cleaned_and_bounded`.

## Gotcha: the shared build folder serves another worktree's crate

All four workers build `atrium-agents` into the same `CARGO_TARGET_DIR`. Cargo's fingerprints and dep-info use workspace-relative paths, so a lib another worktree built after my last edit looked fresh and was used for my tests: `cargo check` failed with "`CodexOptions` has no field `system_dir`" although the field was in my source. Touching my changed source files (newer mtime) made cargo rebuild. The verification task should use its own build folder (as D-123 says, one branch at a time), or touch the crate's sources first.

## Not changed (outside my paths)

- Tests in other crates that build `CodexAdapter::new()` (the daemon's) still read the real `/etc/codex`, as before. They can set `CodexOptions::system_dir` if wanted.
- The daemon could pass Atrium's runtime folder to the Claude adapter for its MCP folder (m3 alternative); not needed now.

## For the orchestrator to run

Full Definition of Done (fish):

```fish
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
scripts/check-protocol-ts
cargo test --workspace --no-fail-fast
```

The tests this task added or changed:

```fish
cargo test -p atrium-agents --lib codex::settings::tests
cargo test -p atrium-agents --lib claude::settings::tests
cargo test -p atrium-agents --lib claude::adapter::tests::a_folder_already_at_the_chosen_path_is_never_reused
cargo test -p atrium-agents --test codex_live_fixes probe_
cargo test -p atrium-agents --test codex_adapter a_hooks_file_added_between_turns_is_reported_before_the_next_turn
cargo test -p atrium-agents --test codex_adapter mcp_env_values_never_reach_the_codex_argv
cargo test -p atrium-agents --test codex_adapter conflicting_mcp_env_values_or_bad_names_refuse_the_start
cargo test -p atrium-agents --test codex_adapter config_becomes_cli_arguments_and_thread_params
cargo test -p atrium-agents --test codex_adapter enforcement_inspects_user_dir_and_untested_version
cargo test -p atrium-agents --test claude_normalizer pre_session
cargo test -p atrium-agents --test claude_normalizer a_failed_start_puts_its_diagnostics_in_error_details
cargo test -p atrium-agents --test claude_normalizer a_start_that_fails_with_a_result_error_uses_its_message
cargo test -p atrium-agents --test claude_golden
cargo test -p atrium-agents --test codex_golden
cargo test -p atrium-agents --test consistency
```

`an_unreadable_hooks_file_downgrades` and `managed_settings_folders_are_read_and_an_unreadable_one_is_not_inspected` skip their `0000`-permission part when run as root (root can read the file anyway); the rest of each test still runs.
