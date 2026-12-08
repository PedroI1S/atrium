<!-- Reviewer: GPT-6 Astra via codex exec, read-only. Round 2 = agent/orchestrator/M2S1-contract-code d0fae13..1ebf525. 2026-12-08. -->

# M2S1 contract code review, round 2

## Verdict

**approve** — no findings. The round 2 diff closes findings 1–9 and implements the prior CR rulings. I found no further divergence in the frozen Rust interfaces, derives, limits, dependency direction, schema, or stub ownership. Schema 0002 remains DDL-only. Fixture expectations are consistent; the suite now contains **6 valid / 15 invalid** fixtures. Existing M1 assertions and JSON shapes remain unchanged apart from intended protocol additions, and daemon stubs return errors. Deferring comprehensive TS exports to 13a is acceptable under the explicit §2 allocation: those Rust declarations already exist, and regenerating the current exporter’s output closes the stale-bindings finding. Verification remains limited: `cargo check` was blocked by the read-only `/home/rodrigo/.tccr` filesystem; I did not rerun the file-creating TS check or independently reproduce the writer’s test results. No files were changed.

## Findings

None.

## Round 1 findings

1. **Fixed** — `policy.rs:265` adds both workspace scopes; `policy/v4/rules.rs:793` prevents workspace rules matching; `policy/ledger.rs:204` narrows workspace remembers to the thread; daemon `commands.rs:225,679` rejects both creation paths.
2. **Fixed** — `core/src/lib.rs:440` adds the three borrowed `PolicyInput` fields; `policy/gate.rs:244` wires them from `SessionGateConfig`. Existing inputs receive Home defaults.
3. **Fixed** — daemon `Cargo.toml` declares `atrium-git` and `atrium-checks`; `Cargo.lock` includes both dependencies.
4. **Fixed** — stored-`LeafId` replacement coverage belongs to 07a in `daemon/tests/m2s1_worktrees.rs:27`; git retains path/ancestor validation.
5. **Fixed** — bridge/window/channel stubs moved to `app/src-tauri/tests/m2s1_bridge.rs`, owned by 09; client tests cover transport.
6. **Fixed** — findable stubs now cover the identified S11/S16/S17/S18, store, registration, UI, performance and demo gaps. §2 explicitly assigns the new 13b paths. `m2s1_recovery.rs:62` specifies the row-deletion/unlink crash window.
7. **Fixed** — boundary fixtures cover 64/65-byte names, 8,192/8,193-byte commands, 1s/0s timeouts and extra check-table keys; daemon load-boundary coverage addresses oversized/non-UTF-8 files.
8. **Fixed** — `m2s1_streams.rs:27` explicitly permits verified App and Dev, with separate Agent and unverified-App rejection stubs.
9. **Fixed** — `bindings/protocol.ts` was regenerated, mechanical UI consumers updated, and §2 records the ownership exception. The writer reports `check-protocol-ts` passes; comprehensive exports remain explicitly assigned to 13a.

- **CR (a): Fixed** — the rejected deferral was removed; both workspace scopes are frozen now.
- **CR (b): Fixed** — the rejected deferral was removed; `folder: Option<&Path>`, `git_dirs: &[PathBuf]`, and `workspace_id: Option<&WorkspaceId>` are present.
- **CR (c): Fixed** — accepted shapes and names are recorded: `ConfigFile { text, sha256, state }`, `StreamOpened { stream_id }`, update payloads `workspace/worktree/block/run/op/terminal`; limits **64, 64, 256 and 1,048,576 bytes**, respectively.
- **CR (7): Fixed** — stale generated bindings were addressed in this change. Missing comprehensive exports are a distinct, explicitly allocated 13a deliverable, not permission to leave the generation check failing.