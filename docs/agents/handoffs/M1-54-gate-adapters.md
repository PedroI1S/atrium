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

## Round 1 rework

Sonnet's round 1 review (`docs/agents/reviews/M1-54-gate-adapters-round1.md`, at `9ceed9e5`) asked for changes. Findings 1–5 are fixed on this branch, one commit each; finding 6 (a live confirmation of `env_vars`) is the orchestrator's.

### Finding 1 (major): broken requirements and project configs fail closed (`500cc47f`)

**Cause.** In `codex/settings.rs` `inspect`, only `FileRole::Hooks` added `ExternalHooks` when a file was unreadable or invalid. A `requirements.toml` or project-layer `.codex/config.toml` that didn't parse, or that couldn't be read, was only `inspected: false`. `coverage_for` reads only the reasons, so the gated classes stayed ProviderGated although the file might declare `[hooks]` or `features.hooks`.

**Fix.** Every role now adds `ExternalHooks` along with `inspected: false`:
- a `config.toml` (any layer) or `requirements.toml` that doesn't parse ("… config doesn't parse (…): treated as hooks outside Atrium");
- any inspected file that exists but can't be read (any error other than NotFound).

The same holds for a plugins folder that exists but can't be listed (an extra, because a plugin can carry hooks).

**Test.** `codex::settings::tests::broken_requirements_and_project_configs_fail_closed`. Each case asserts `external_hooks()` and `gated_classes_are_unknown`:
- a malformed `system/requirements.toml` (source not inspected, no sha);
- a folder at the `requirements.toml` path (unreadable);
- a `0000` `requirements.toml` (skipped as root);
- a malformed ancestor `proj/.codex/config.toml` with the cwd at `proj/sub` (a ProjectSettings source, not inspected);
- a file where `.codex/plugins` should be.

### Finding 2 (major): MCP env names that would reconfigure Codex are refused (`d88765b0`)

**Cause.** `process_env` set the MCP servers' variables on the Codex child itself. So `HOME`, `PATH`, `CODEX_HOME`, `LD_PRELOAD` and the like changed Codex, while `build_descriptor` inspected the configuration of Atrium's own environment.

**Fix.** `process_env(config, opts)` now takes the `CodexOptions`, and `start_session` calls it before the spawn (as before). It returns `AdapterError::Unsupported` for:
- a name in `RESERVED_ENV_NAMES` or starting with one of `RESERVED_ENV_PREFIXES` (both public in `codex/adapter.rs`). Names are compared without case, because proxy variables are read in both cases;
- a name the child already has with a different value:
  - from `config.env`, which wins;
  - otherwise inherited from Atrium's environment.

  The same value is fine;
- the existing refusals: a bad name, or two servers giving one name different values.

The inherited environment comes through a new seam, `CodexOptions::inherited_env: Option<Vec<(String, String)>>`:
- `None` (the default) reads this process's environment with `std::env::var`;
- tests pass `Some(...)` and never touch the test process's environment;
- its `Debug` prints names only.

The `McpServer` doc comment in `lib.rs` says this.

The reserved names, each with the reason it is reserved:

| Name or prefix | Why |
|---|---|
| `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `TMPDIR`, `TMP`, `TEMP` | Where Codex finds programs, its home (`~/.codex`), who it runs as, the shell it runs commands with, and where it writes temporary files. |
| `BASH_ENV`, `ENV`, `ZDOTDIR`, `PROMPT_COMMAND`, `IFS` | Shell startup files and parsing for the commands Codex runs, which inherit its environment. |
| `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY`, `SSL_CERT_FILE`, `SSL_CERT_DIR` | Where Codex's model traffic goes, and which TLS roots it trusts. |
| `RUST_LOG` | What Codex, a Rust binary, logs. |
| `CODEX_*` | Codex's own settings. `CODEX_HOME` picks the folder the inspector reads. |
| `OPENAI_*` | The API key and the base URL. |
| `LD_*` | The Linux `ld.so` loader: `LD_PRELOAD`, `LD_LIBRARY_PATH`, `LD_AUDIT`. |
| `DYLD_*` | The macOS `dyld` loader. |
| `NODE_OPTIONS`, `NODE_PATH`, `NODE_REPL_EXTERNAL_MODULE` (exact names; round 2), `NODE_COMPILE_CACHE` (round 3) | The npm `codex` is a Node launcher. These load code: preloads, the module search path, a module in place of the REPL, and a folder of previously compiled module code. |
| `NODE_EXTRA_CA_CERTS`, `NODE_TLS_REJECT_UNAUTHORIZED`, `NODE_USE_SYSTEM_CA`, `OPENSSL_CONF` (exact names; round 2) | Which TLS roots Node trusts, and whether it checks them. `OPENSSL_CONF` is the OpenSSL configuration file Node loads at startup. |
| `NODE_USE_ENV_PROXY` (exact name; round 2) | Node routes its requests through the proxy variables. |
| `XDG_*` | Configuration and cache folders. |
| `GIT_*` | Codex runs `git` for the project root and status, and `GIT_DIR` or `GIT_CONFIG_*` would change what it runs. |

**Tests** (`tests/codex_adapter.rs`; `opts()` now sets `inherited_env: Some(Vec::new())`):
- `mcp_env_names_that_reconfigure_codex_refuse_the_start`. Each of these is refused with `Unsupported` before the spawn (`on_spawn` never fires, and the message carries no value): `HOME`, `CODEX_HOME`, `PATH`, `LD_PRELOAD`, `LD_LIBRARY_PATH`, `DYLD_INSERT_LIBRARIES`, `SHELL`, `BASH_ENV`, `TMPDIR`, `OPENAI_BASE_URL`, `OPENAI_API_KEY`, `HTTPS_PROXY`, `https_proxy`, `SSL_CERT_FILE`, `NODE_OPTIONS`, `GIT_CONFIG_GLOBAL`, `XDG_CONFIG_HOME`, `RUST_LOG`, `Codex_Sandbox`.
- `an_mcp_env_name_inherited_with_another_value_refuses_the_start`:
  - an inherited `MCP_TOKEN=sk-parent` refuses an MCP value `sk-child`;
  - the same value is accepted;
  - a session `config.env` value wins over the inherited one.
- Updated for the new signature: `conflicting_mcp_env_values_or_bad_names_refuse_the_start` and `mcp_env_values_never_reach_the_codex_argv`.

### Finding 3 (minor): an unresolvable linked worktree fails closed (`9fb66a01`)

**Cause.** `linked_worktree` returned `None` both for "not a worktree" and for "a `.git` file that can't be resolved". So the main checkout's `.codex/hooks.json` was skipped silently.

**Fix.** `linked_worktree` now returns `Worktree::{NotLinked, Linked { root, main }, Unresolved(.git path)}`:

- **NotLinked:**
  - no `.git` above the cwd;
  - a `.git` folder;
  - a `.git` file whose git folder has no `commondir`: a submodule (`.git/modules/<name>`, `gitrepository-layout`);
  - a worktree of a bare repository.
- **Unresolved:**
  - `.git` can't be stat'ed (other than NotFound), or is neither a file nor a folder;
  - the `.git` file can't be read, or has no `gitdir:` line;
  - the git folder isn't a folder;
  - `commondir` can't be read (other than NotFound) or is empty;
  - `commondir` doesn't canonicalize to a folder.

`.git` is now followed through symlinks. For Unresolved, `inspect` records an `Other` source at the `.git` path (`inspected: false`, no sha) and `ExternalHooks`.

**Test.** `codex::settings::tests::a_linked_worktree_that_cannot_be_resolved_downgrades`. There are five layouts, each with the cwd at `wt/src`: `no-gitdir-line`, `missing-gitdir`, `commondir-nowhere`, `commondir-unreadable` (a folder at `commondir`) and `commondir-empty`. Each asserts:
- the `wt/.git` source is not inspected;
- `ExternalHooks` is present;
- the gated classes are Unknown.

A submodule layout reports no sources and no reasons. `a_linked_worktree_reads_the_main_checkouts_hooks` still covers the resolved case.

### Finding 4 (nit): no `EnforcementChanged` on unchanged turns (`3e5b2d73`)

**Fix.** `a_hooks_file_added_between_turns_is_reported_before_the_next_turn` now asserts:
- turn 1 has no `EnforcementChanged` at all (new helper `enforcement_changed`);
- turn 2 has exactly one, and it comes before `TurnStarted`;
- a third turn with nothing changed has a `TurnStarted` and no `EnforcementChanged`.

The fake's `--version` and the handshake's `userAgent` both give 0.163.0, so the descriptor doesn't change at the handshake either.

### Finding 5 (nit): `examples/codex-fake.rs` is outside the owned paths

The brief's owned paths are `src/claude/`, `src/codex/`, the `McpServer` doc in `lib.rs`, and `tests/`. `crates/atrium-agents/examples/codex-fake.rs` is not among them. I changed it for the original M3 work (commit `94c0a183`): `FAKE_AUDIT_ENV=A,B` records those variables in `audit.json`, so `mcp_env_values_never_reach_the_codex_argv` can see what the child received. The coordinator accepted keeping it there for this task, so it stays. It is test-only: it changes nothing unless `FAKE_AUDIT_ENV` is set. Round 1 didn't touch it.

### Round 1 tests to run

```fish
cargo test -p atrium-agents --lib codex::settings::tests::broken_requirements_and_project_configs_fail_closed
cargo test -p atrium-agents --lib codex::settings::tests::a_linked_worktree_that_cannot_be_resolved_downgrades
cargo test -p atrium-agents --lib codex::settings::tests
cargo test -p atrium-agents --test codex_adapter mcp_env_names_that_reconfigure_codex_refuse_the_start
cargo test -p atrium-agents --test codex_adapter an_mcp_env_name_inherited_with_another_value_refuses_the_start
cargo test -p atrium-agents --test codex_adapter conflicting_mcp_env_values_or_bad_names_refuse_the_start
cargo test -p atrium-agents --test codex_adapter mcp_env_values_never_reach_the_codex_argv
cargo test -p atrium-agents --test codex_adapter a_hooks_file_added_between_turns_is_reported_before_the_next_turn
```

The full Definition of Done above still applies. The `0000` part of `broken_requirements_and_project_configs_fail_closed` is skipped when run as root.

As before, I ran only `cargo fmt --all`, `cargo check --workspace --tests` and `cargo clippy -p atrium-agents --tests --examples -- -D warnings`, all clean, with `CARGO_TARGET_DIR=/Users/pedro/atrium-wt/.target-workers` and the changed sources touched first. None of the tests were run.

## Round 2 rework

Sonnet's round 2 review (`docs/agents/reviews/M1-54-gate-adapters-round2.md`) found one minor issue and one nit, both in the reserved MCP env names. The round 1 table above is updated to match.

### Finding 1 (minor): Node variables by exact name, not a `NODE_` prefix (`b248d84e`)

**Cause.** The `NODE_` entry in `RESERVED_ENV_PREFIXES` also refused `NODE_ENV` and other ordinary settings for Node MCP servers, with no security gain.

**Fix.** `NODE_` is gone from `RESERVED_ENV_PREFIXES`. `RESERVED_ENV_NAMES` gains the exact names below. I took them from the "Environment variables" list in Node's CLI documentation (nodejs.org/api/cli.html), keeping those that load code, change TLS trust or reroute traffic:

- **Load code:**
  - `NODE_OPTIONS`: `--require` and `--import` preload modules;
  - `NODE_PATH`: where modules load from;
  - `NODE_REPL_EXTERNAL_MODULE`: a module loaded in place of the REPL;
  - `NODE_COMPILE_CACHE` (added in round 3): a folder Node loads previously compiled module code from.
- **Change TLS trust:**
  - `NODE_EXTRA_CA_CERTS`;
  - `NODE_TLS_REJECT_UNAUTHORIZED`;
  - `NODE_USE_SYSTEM_CA`;
  - `OPENSSL_CONF`: an OpenSSL configuration file Node loads at startup. It is not `NODE_`-prefixed, but Node documents it, and it can change TLS settings and load OpenSSL providers.
- **Reroute traffic:** `NODE_USE_ENV_PROXY`. Node then routes requests through `HTTP_PROXY`/`HTTPS_PROXY`/`NO_PROXY`, which are already reserved.

Matching is still case-insensitive. I considered and did not reserve:
- `NODE_ICU_DATA`: `Intl` data;
- `NODE_PRESERVE_SYMLINKS`;
- `NODE_DEBUG` and `NODE_REDIRECT_WARNINGS`;
- `NODE_ENV` and the colour and warning switches.

The `McpServer` doc comment in `lib.rs` now names the Node variables and says other `NODE_*` names such as `NODE_ENV` are fine.

**Test.** `codex_adapter::node_env_is_accepted_but_node_variables_that_load_code_are_refused`:
- `process_env` accepts `NODE_ENV=production` and passes it through;
- the start is refused before the spawn, with no value in the error, for each of: `NODE_OPTIONS`, `node_options`, `NODE_PATH`, `NODE_REPL_EXTERNAL_MODULE`, `NODE_COMPILE_CACHE` (round 3), `NODE_EXTRA_CA_CERTS`, `NODE_TLS_REJECT_UNAUTHORIZED`, `NODE_USE_SYSTEM_CA`, `OPENSSL_CONF`, `NODE_USE_ENV_PROXY`.

`NODE_OPTIONS` is also still in `mcp_env_names_that_reconfigure_codex_refuse_the_start`.

### Finding 2 (nit): the reserved-name refusal offers a way out (`0e5fecf8`)

**Fix.** The `Unsupported` message for a reserved name now ends: "Give the server this value under another variable name (for example MY_SERVER_API_KEY) and have the server read that one". It still names the variable and the server, but no value. The `McpServer` doc comment says the same.

**Test.** `codex_adapter::a_reserved_name_refusal_offers_another_variable_name`. For an MCP `OPENAI_API_KEY`, the error names `OPENAI_API_KEY`, contains "another variable name" and `MY_SERVER_API_KEY`, and doesn't contain the value.

### Round 2 tests to run

```fish
cargo test -p atrium-agents --test codex_adapter node_env_is_accepted_but_node_variables_that_load_code_are_refused
cargo test -p atrium-agents --test codex_adapter a_reserved_name_refusal_offers_another_variable_name
cargo test -p atrium-agents --test codex_adapter mcp_env_names_that_reconfigure_codex_refuse_the_start
cargo test -p atrium-agents --test codex_adapter
```

The same three commands as before were run and were clean. No tests were run.

## Round 3 rework

The round 3 review (`docs/agents/reviews/M1-54-gate-adapters-round3.md`) had one nit: reserve `NODE_COMPILE_CACHE`, the open call from round 2. It is now in `RESERVED_ENV_NAMES` and in the doc comment's "load code" bullet. It is also added to `node_env_is_accepted_but_node_variables_that_load_code_are_refused` and to the lists above.

To run: `cargo test -p atrium-agents --test codex_adapter node_env_is_accepted_but_node_variables_that_load_code_are_refused`. Only fmt, check and clippy were run, all clean.
