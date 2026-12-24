# issue53-codex-profiles handoff

Atrium now reads `$CODEX_HOME/<name>.config.toml` for the active Codex profile and reports it as the profile's source. All five points of the brief are done. The four findings of review round 1 are fixed (see "Round 2"). The writer ran no test; the orchestrator verified round 1, and **round 2 isn't verified yet**.

## What changed
`crates/atrium-agents/src/codex/settings.rs`, and one `rustix` line each in `crates/atrium-agents/Cargo.toml` and `Cargo.lock` (no new package).

1. **The file is a layer.** `read_profile_file` records it as an `ExplicitSettings` source (path, SHA-256, `inspected: true`). Its hooks, plugins and `model_reasoning_summary` count as the base config's do.
2. **Plain names only.** The check from `profile_sets_summary` moved into `read_profile_file`, which is now the only reader of that file. A name that fails it reads nothing.
3. **Older versions.** `[profiles.<name>]` is the source when the file doesn't exist. When both exist, the file wins.
4. **`cli_profile_override`** still reads the config-pair forms, with a comment that says why.
5. **Never less access than Codex has.** See the "unknown" rows below. In the report, "unknown" is an `ExternalHooks` reason, which makes the gated classes `Unknown`, plus `inspected: false`: what a broken `config.toml` gives today.

**The Codex version isn't used.** `settings.rs` doesn't know it. `inspect_launch` in `adapter.rs` does (as an `Option`), but passing it on means a new field in `InspectInput` and an edit to `adapter.rs`, which this task doesn't own. So the rule is "the file wins", with one addition: hooks in a `[profiles.<name>]` table are still reported when the file exists, because an older Codex would read the table.

## Precedence
Highest first, for one setting: `-c` pairs, then the project layers, then the profile, then the user's `config.toml`.

| `<name>.config.toml` | `[profiles.<name>]` | Source reported | Summary setting from | Hooks from |
|---|---|---|---|---|
| Readable | No | The file | The file | The file |
| No | Yes | `<config>#profiles.<name>` | The table | Every layer's table |
| Readable | Yes | The file | The file | Both |
| No | No | `profile:<name>`, not inspected | – | – |
| Broken | Yes or no | The file, not inspected | The table, if any | **Unknown** |
| Name isn't a plain file name | Yes or no | The table, or `profile:<name>`, not inspected | The table, if any | **Unknown** |

- "Broken" is not TOML, not UTF-8, unreadable, over 4 MiB, or not a regular file.
- The base config, the project layers and `-c` pairs always add to the last two columns. Hooks are a union: `features.hooks = false` in one place doesn't hide hooks declared in another.
- A plugin's `enabled = false` counts only when every layer and pair that names the plugin says so. Otherwise the hooks of all of them are reported.
- Which profile is active, as before: the `profile` option, then the last `-p` or `profile=` argument, then `profile` in the innermost config.
- **Two profiles on the command line** (`-p a -c profile=b`): each one gets its own row of the table. The report has both sources, both sets of hooks and both files' plugins, and the summary counts as set if either sets it. `active_profile` is still one name, chosen as above.

`-c` pairs, by what can be read:

| Pair | Read as |
|---|---|
| Valid TOML | That TOML |
| Its value isn't TOML (`hooks.managed_dir=/x`) | The value is a string; the pair is split at the first `=` outside quotes |
| Its unquoted key isn't TOML (`plugins.a@b.enabled=true`) | Each part between dots is a name |
| Its key can't be read | **Unknown** if the pair contains `hooks` or a `\`; ignored otherwise |

## Also changed, in the same file
- **A size limit for every config file.** The crate had none, so "too large" had no meaning. `read_config` (4 MiB, regular files only) now reads the profile file and also `config.toml`, `hooks.json` and `requirements.toml`. Side effect: a `config.toml` linked to `/dev/null` used to count as an empty config and is now "unknown".
- **`-c` pairs that enable or declare hooks** (`features.hooks=true`, `hooks.…`, `profiles.<active>.features.hooks=true`) are reported. See the next section.

## Round 2
The findings of `docs/agents/reviews/issue53-codex-profiles-round1.md`:

1. **Pairs: fixed.** One reader, `read_pair`, serves hooks, plugins, `profile` and `model_reasoning_summary`, as the table above shows. A plugin that a pair names is now a source too (`command line#plugins.<name>`), as it is in a file. The pair itself is never shown, since it may hold a secret.
2. **Two profiles: fixed.** Both are reported. `active_profile` keeps #40's rule. The end of `config_pairs_come_before_the_profile_file`, which asserted the opposite, is replaced by a test of its own.
3. **`read_config`: fixed**, after the brief was widened to `Cargo.toml`. It opens once, without blocking (`O_NONBLOCK`), checks the opened file and then reads up to 4 MiB. There is no check on the path any more, so nothing can change in between. It also passes `O_NOCTTY`: a path that leads to a terminal is now opened before it is refused, and must not become the daemon's controlling terminal.
4. **Plugins: fixed**, and the sentence above is corrected.

## Found on the way, already on `dev`
Fixed here, because they made the report claim less than Codex has:
- A `-c` pair that declares hooks wasn't reported at all.
- Only the innermost `[profiles.<name>]` table was looked at, so a project's table for the same profile hid the hooks in the user's.

Not fixed:
- `--enable <feature>` isn't read. Hooks declared in any inspected file or `-c` pair count without it, so I know of no case where it matters.
- `rules/` and `plugins/` files are still read whole, with no size limit and no check for a pipe or a device (`rules_from_entries`, `plugins_from_entries`).

## Tests
All use a throwaway `CODEX_HOME` and system folder.

| Test | Without the change |
|---|---|
| `a_profile_file_is_the_profiles_source` | Fails |
| `a_profile_table_is_read_when_there_is_no_file` | Fails in its second half (the hidden hooks) |
| `a_profile_file_wins_over_the_table` | Fails |
| `a_profile_without_a_file_or_a_table_is_uninspected` | Passes: it guards today's behaviour |
| `a_profile_name_that_is_not_a_file_name_reads_nothing_and_downgrades` | Fails (no "unknown") |
| `a_broken_profile_file_downgrades_as_a_broken_config_does` | Fails |
| `a_base_config_that_is_too_large_downgrades` | Fails |
| `config_pairs_come_before_the_profile_file` | Fails |

The right column was written from reading the code, and the verification below confirmed it. To see it again, keep the tests and `MAX_CONFIG_BYTES` (two tests use it) and restore the rest of the old code.

Round 2, against round 1's code. This column is what I expect from reading the code; nobody has run it yet:

| Test | Without round 2 |
|---|---|
| `hooks_in_a_config_pair_are_found_in_every_spelling` | Fails |
| `quoted_profile_and_summary_keys_are_read` | Fails |
| `a_profile_flag_and_a_different_profile_pair_are_both_reported` | Fails |
| `an_opened_device_is_not_an_empty_config` | Passes: round 1 checked the path. Fails without the `is_file` check |
| `a_named_pipe_without_a_writer_never_blocks` | Passes, for the same reason. Fails after 20 s without `OFlags::NONBLOCK` |
| `a_disabled_plugins_hooks_count_when_another_layer_names_it` | Fails |

## Verified, round 1 only (macOS, commit `515d183e`, a build folder used by one worktree at a time)
- `cargo fmt --all --check` and `cargo clippy -p atrium-agents --all-targets -- -D warnings`: clean.
- `cargo test -p atrium-agents`: 359 passed, 0 failed, 0 ignored.
- The new tests on `dev`'s code: the seven named above fail, and `a_profile_without_a_file_or_a_table_is_uninspected` passes, as expected.
- No real `codex` was run. Linux: only in CI.

## Verified, round 2 (macOS, commit `9c8ec562`)
- Format and clippy are clean. `atrium-agents`: 365 passed, 0 failed.
- With round 1's code under round 2's tests, the four tests of findings 1, 2 and 4 fail. Without `OFlags::NONBLOCK` the pipe test fails; without the `is_file` check the device test does.

## For the verification task
Run in the worktree, with the toolchain the repo pins:

```
cargo fmt --all -- --check
env CARGO_TARGET_DIR=/Users/pedro/.t-53 cargo clippy --locked -p atrium-agents --all-targets -- -D warnings
env CARGO_TARGET_DIR=/Users/pedro/.t-53 cargo test --locked -p atrium-agents
```

365 tests are expected (359 and six new ones). In both rounds I ran only `cargo fmt --all` and `cargo check -p atrium-agents --tests` (clean).

## Not covered
Assumptions about Codex that I couldn't check, since a worker never runs it:
- **The layer's place** (above the user's config, below the project's) comes from the help text quoted in #53. It changes nothing in the report today, where hooks and plugins are a union.
- **What 0.177 does with a missing file, a name with a separator, or an old `[profiles.<name>]` table.** The report is the cautious one in each case, except a missing file, which gives "not inspected" with no hooks reason, as on `dev`.
- **An older Codex with both a file and a table that sets `model_reasoning_summary`:** Atrium goes by the file and may send `summary: "auto"` over the table's choice. This isn't about access.
- **`-p a -c profile=b`:** which one an older Codex loads. The report covers both, but `active_profile` may name the one it doesn't load. Codex 0.177 refuses the pair.
- **How Codex reads a pair's key:** as TOML, or split at every dot with the quotes kept. Atrium reads quoted keys as TOML; if Codex doesn't, the report may name hooks that Codex won't run, not the other way round, as far as I can see.
- **How Codex merges a plugin's settings across layers.** The report assumes it merges them key by key, which is the cautious reading.

Not tested:
- A path that changes while it is being read (finding 3's race). With one open there is no gap left to test; the pipe and device tests cover the two halves.
- `O_NOCTTY`.

The pipe test runs the `mkfifo` program directly, without a shell: `rustix` has no `mkfifo` on macOS.
