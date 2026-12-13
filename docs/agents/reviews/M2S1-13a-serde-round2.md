<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 2 = agent/sonnet/M2S1-13a-serde 908f24c. 2026-12-13. -->

# M2S1-13a-serde review, round 2

## Verdict

**approve** — no findings of any severity. Both round 1 findings are resolved. The full branch diff, including CR-28, satisfies this task’s scope. Offline tests pass (20 passed, none failed or ignored), and clippy passes with `-D warnings`.

## Findings

None.

## Requirements

Paths below are relative to `crates/atrium-protocol/` unless stated otherwise. §8 gives this task one unnumbered sentence; its clauses are assessed separately.

- **§8: comprehensive generated TypeScript — met by inspection.** `examples/export-ts.rs:80` registers the new types, including otherwise unreachable reply types; `bindings/protocol.ts` contains their exports. Generation and app typecheck passes are recorded in the handoff; those commands were not rerun under this review’s command restrictions.
- **§8: serde shapes for every new type — met.** `tests/m2s1_serde.rs:1644`, `every_new_type_has_a_serde_shape`, invokes explicit JSON assertions for workspace, git, checks, terminal, thread, policy, command, message, and error additions. Existing `tests/serde_shape.rs:190` also covers `MessageCompleted.elapsed_ms`.
- **§8/§3.4: `StartThread` without `location` — met.** `tests/m2s1_serde.rs:1657`, `start_thread_without_location_is_home`, proves the Home default, serialization omission, explicit Home, and a non-Home round-trip.
- **§3.4/S16: handshake shape compatibility — met.** `tests/m2s1_serde.rs:1726`, `hello_without_replace`, proves missing/null `replace`, both stop modes, and the `Incompatible` shape.
- **S14: largest-instance response/message coverage — met.** `tests/m2s1_serde.rs:2073`, `s14_largest_instances_fit_max_response_bytes`, covers all 12 new server variants and new reply shapes; `:2350`, `s14_check_run_list_fits_max_response_bytes`, covers the maximum run list. Both assert serialized size and round-trip.
- **CR-28: check-error cap — met within this task’s scope.** `src/limits.rs:118` defines 256 bytes; `src/checks.rs:72` and `:127` document both fields. The maximum-list test uses that cap. Producer enforcement belongs to M2S1-03 and M2S1-07a under D-246.

## Earlier findings

1. **Resolved:** the four omitted S14 cases now appear at `tests/m2s1_serde.rs:2086` and reach `assert_fits`.
2. **Resolved:** `docs/agents/handoffs/M2S1-13a-serde.md:8` correctly distinguishes 31 command variants from 32 fixtures.

## Checked and fine

- All four original stubs retain their names and are enabled; explicit JSON expectations detect shape changes.
- Changes stay within owned paths and the authorized CR-28 paths. Frozen serde declarations are unchanged.
- Fixtures remain in memory; no subprocess, filesystem cleanup, credential, or race issues were found.
- Handoff coverage and test counts agree with the code and observed results.
- Tests and clippy used toolchain 1.99.1, the prescribed `/tmp` target directory, four build jobs, and `--offline`.
- No tracked files were changed or committed; the worktree remains clean.
