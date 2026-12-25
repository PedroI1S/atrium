# issue53-codex-profiles review, round 2 (Neon)

## Verdict

**approve** — no findings. All four findings from round 1 are fixed cleanly, with no regressions introduced in the rework.

## Findings

None.

## Already on dev

- **Untrusted project `config.toml` overwriting `config_profile` from user/system `config.toml`** ([settings.rs:196-201](../../../crates/atrium-agents/src/codex/settings.rs#L196-L201)): Atrium reads every ancestor `.codex/config.toml` without knowing which projects Codex trusts. On older Codex versions that accept `profile = …` in `config.toml`, an untrusted project's `profile = "clean"` overwrites `config_profile` set to `"evil"` in `$CODEX_HOME/config.toml`.
- **`CodexOptions::profile` vs `-p` in `extra_args`** ([settings.rs:1022-1046](../../../crates/atrium-agents/src/codex/settings.rs#L1022-L1046), [adapter.rs:163-185](../../../crates/atrium-agents/src/codex/adapter.rs#L163-L185)): `process_args` places `-p <opts.profile>` before `extra_args`, whereas `cli_profile_override` and `cli_profiles` return `input.profile` without also checking `-p` flags in `args` (`input.profile` combined with `-c profile=…` is now covered by `cli_profiles`).
- **Unbounded/blocking reads outside `read_config`**: `rules_from_entries` ([settings.rs:605](../../../crates/atrium-agents/src/codex/settings.rs#L605)), `plugins_from_entries` ([settings.rs:684](../../../crates/atrium-agents/src/codex/settings.rs#L684), [settings.rs:713](../../../crates/atrium-agents/src/codex/settings.rs#L713)), and `linked_worktree` ([settings.rs:379-397](../../../crates/atrium-agents/src/codex/settings.rs#L379-L397)) still use `fs::read` / `fs::read_to_string` without a size cap or non-blocking regular-file check.
- **`--enable <feature>`** is not parsed (noted in the handoff).

## Checked and fine

- **Round 1 fixes verified (`git diff 134d81c6 HEAD`):**
  1. **Config pairs (`read_pair`, `split_pair`, `record_config_pairs`):** One parser serves hooks, plugins, `profile`, and `model_reasoning_summary` (also closing round 1's `Already on dev` note on quoted `profile`/`model_reasoning_summary` keys). Quoted keys (double-quoted with `\"` escapes and single-quoted TOML literal strings), `=` inside quotes, profile-scoped `hooks.*` with non-TOML values, unquoted dotted keys with non-TOML characters like `@`, and `plugins.<name>.hooks.*` are all handled; unreadable keys fail closed when containing `hooks` or `\`; pair values are never echoed into reasons or sources.
  2. **Two CLI profiles (`-p a -c profile=b`):** `cli_profiles` collects both candidates; `inspect` reports both sources, both sets of hooks, both files' plugins, and `-c profiles.<name>.*` for both, while preserving `#40`'s `active_profile` rule.
  3. **`read_config` TOCTOU and blocking:** Opens once with `rustix::fs::OFlags::NONBLOCK | OFlags::NOCTTY` via `OpenOptionsExt::custom_flags`, checks `file.metadata()?.is_file()` on the opened descriptor, and reads at most `MAX_CONFIG_BYTES + 1` bytes. No path/fd race, no FIFO hang, no controlling-terminal acquisition, and regular-file symlinks still work.
  4. **Cross-layer plugin re-enabling (`record_config_plugins`):** A plugin is skipped only when every config layer and `-c` pair naming it has `enabled = false`; otherwise hooks from every layer naming it are reported, and CLI-named plugins are recorded as `command line#plugins.<name>` sources.
- **Brief points 1–5 & 4 MiB limit:** All five requirements hold; Atrium never reports less access or fewer hooks than Codex will have across base/project configs, tables, `<name>.config.toml`, and `-c` pairs; hostile profile names (including from project configs and NUL/oversize names) cannot escape `CODEX_HOME` and fail closed; `MAX_CONFIG_BYTES` (4 MiB) does not affect ordinary configs (only the documented `/dev/null` symlink case).
- **Tests:** All 14 new tests (8 round 1 + 6 round 2; 26 → 34 → 40 in [settings.rs](../../../crates/atrium-agents/src/codex/settings.rs), 351 → 359 → 365 in `atrium-agents`) use isolated temp `CODEX_HOME`/`system_dir` paths, test what they claim, are portable across macOS and Linux (including `mkfifo` with synchronous `.status()` and a 20 s receive timeout in `a_named_pipe_without_a_writer_never_blocks`), leave no processes or files behind on pass, and fail against the pre-fix code where stated.
- **Owned paths, comments, and handoff:** Worker commits touch only [settings.rs](../../../crates/atrium-agents/src/codex/settings.rs), [issue53-codex-profiles.md](../../../docs/agents/handoffs/issue53-codex-profiles.md), one `rustix` dependency line in [Cargo.toml](../../../crates/atrium-agents/Cargo.toml), and the matching single dependency line in [Cargo.lock](../../../Cargo.lock) (no new package). Comments, tables, and test counts match the code (the orchestrator's appended `## Verified, round 2` section in [issue53-codex-profiles.md](../../../docs/agents/handoffs/issue53-codex-profiles.md#L98-L100) supersedes the worker's pre-verification notes on lines 3 and 80).
