<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 1 = agent/sonnet/M2S1-13a-serde 1e8ae52. 2026-12-13. -->

# M2S1-13a-serde review, round 1

## Verdict

**request changes**. The offline test suite passes (20 passed, none ignored), and clippy passes with `-D warnings`. The serde coverage and CR-28 changes look sound, but S14’s required size coverage is incomplete, and the handoff overstates that coverage and the command count.

## Findings

1. **Minor — `crates/atrium-protocol/tests/m2s1_serde.rs:2073`**: The S14 size-test cases omit `WorkspaceRemoved`, `WorktreeRemoved`, `BlockRemoved`, and `WorkspacesSynced`. Their shape tests never call `assert_fits`. S14 explicitly requires the largest instance of **every** new response and message type. Add these four cases, using maximum legal identifiers where applicable. Update the comprehensive-coverage claim in `docs/agents/handoffs/M2S1-13a-serde.md:11`.

2. **Nit — `docs/agents/handoffs/M2S1-13a-serde.md:8`**: “all 33 new `DaemonCommand` variants” is inaccurate. The command table contains 32 fixtures covering 31 distinct new variants; `RunChecks` appears twice. The modified `StartThread` is tested separately. Correct the count and distinguish variants from fixtures.

## Requirements

- **§8: generated TypeScript exports — met by inspection.** `examples/export-ts.rs:80` onward registers all new protocol types, including otherwise unreachable response types; the binding diff contains their exports. Generation and app typecheck commands were reported in the handoff; I did not rerun them under this review’s command restrictions.
- **§8: serde shapes for every new type — met.** `tests/m2s1_serde.rs:1644`, `every_new_type_has_a_serde_shape`, checks explicit JSON expectations in both directions for workspace, git, checks, terminal, policy, thread, and wire additions.
- **§8: `StartThread` without `location` — met.** `tests/m2s1_serde.rs:1657`, `start_thread_without_location_is_home`, proves the default, omission on serialization, and explicit locations.
- **§3.4/S16 handshake shape compatibility — met.** `tests/m2s1_serde.rs:1726`, `hello_without_replace`, proves missing/null `replace`, both stop modes, and `Incompatible`’s shape.
- **S14: largest-instance tests for every new response/message — incomplete.** `tests/m2s1_serde.rs:2073`; finding 1. Covered cases assert serialized size and round-trip successfully.
- **CR-28: 256-byte check-error limit — met in this task’s scope.** `src/limits.rs:118`, documentation in `src/checks.rs:73` and `:127`, and `s14_check_run_list_fits_max_response_bytes` at `tests/m2s1_serde.rs:2331`. Message producers enforce truncation in their assigned tasks.

## Earlier findings

Not applicable; round 1.

## Checked and fine

- All four original stubs retain their names and are enabled.
- Explicit JSON expectations make the shape tests sensitive to field and tag changes.
- CR-28 is the only frozen-source change; it adds a constant and documentation without changing serde declarations.
- Other changes stay within owned paths or the authorized change-request/CR-28 paths.
- Tests use in-memory fixtures; no filesystem cleanup, credentials, subprocess, or race concerns were found.
- Offline `cargo test` and `cargo clippy -- -D warnings` passed with the prescribed environment. The worktree remains clean; no tracked files were changed.
