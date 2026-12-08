<!-- Reviewer: GPT-6 Astra via codex exec, read-only. agent/orchestrator/M2S1-contract-code @ d0fae13. 2026-12-08. -->

# M2S1 contract code review, round 1

## Verdict

**rework**. Most declarations faithfully reproduce the contract, but the policy interfaces are incomplete and test coverage/placement needs correction before freeze. Schema 0002 is DDL-only and matches §3.6’s stated requirements; the supplied fixture expectations are consistent with their inputs. The mechanical M1 edits preserve existing assertions and JSON shapes, and daemon command stubs return errors rather than panic. I counted **182 ignored stubs**, not 158. Review was read-only; compilation could not run because the sandbox rejects writes to `/home/rodrigo/.tccr`.

## Findings

1. **Major — [policy.rs:263](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-protocol/src/policy.rs:263): Missing frozen workspace scopes.**  
   `RuleScope::Workspace { workspace_id: WorkspaceId }` and `RememberScope::Workspace` are absent despite §3.4. Deferring these makes the freeze incomplete for policy, UI and TS consumers. **Fix:** add both declarations now, with minimal fail-closed handling in existing exhaustive matches. Coordinate integration with M1-57; leave workspace policy implementation to 06.

2. **Major — [core/lib.rs:421](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-core/src/lib.rs:421): `PolicyInput` lacks S1’s three fields.**  
   Adding them only to `SessionGateConfig` does not provide the promised engine interface. These struct fields do not themselves require new enum-match behavior. **Fix:** freeze borrowed fields consistent with this input type: `folder: Option<&'a Path>`, `git_dirs: &'a [PathBuf]`, `workspace_id: Option<&'a WorkspaceId>`. Supply Home defaults at existing construction sites; implement their policy semantics in 06.

3. **Minor — [daemon/Cargo.toml:14](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-daemon/Cargo.toml:14): Dependency declarations are incomplete.**  
   §2 says the daemon depends on both new crates, but neither dependency is declared. **Fix:** add `atrium-git.workspace = true` and `atrium-checks.workspace = true`, updating the lockfile’s daemon dependency list.

4. **Major — [git/tests/m2s1_git.rs:146](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-git/tests/m2s1_git.rs:146): Stored-leaf removal test has the wrong owner.**  
   The replacement-folder test belongs to 02, but `Git::remove_worktree` receives no recorded `LeafId`; the daemon owns that comparison and removal orchestration. **Fix:** move this stub to daemon `m2s1_worktrees.rs`, owned by 07a. Retain git-level path-validation tests in 02.

5. **Minor — [client/tests/m2s1_client.rs:6](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-client/tests/m2s1_client.rs:6): Bridge tests sit below the implementation they must exercise.**  
   Window ownership, `needs_resync`, Tauri binary channels and window delivery are bridge concerns. Client-crate integration tests cannot directly exercise the application layer above them. **Fix:** place those stubs in 09-owned bridge/stream test locations; keep transport-specific tests in `atrium-client`.

6. **Major — [m2s1_adversarial.rs:1](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-daemon/tests/m2s1_adversarial.rs:1), [m2s1_client.rs:1](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-client/tests/m2s1_client.rs:1), [m2s1_store.rs:1](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-core/tests/m2s1_store.rs:1): Required coverage is not fully represented.**  
   Findable stub gaps include:

   - **S11:** OSC 52, unsafe OSC 8 links, oversized titles and untrusted-output boundaries.
   - **S16/09:** fabricated handshake PID, misleading lock-file identity, and replacement behavior through the client/upgrade path.
   - **S17/15:** installer idempotence, retention/pruning with a running daemon, and stable/development isolation.
   - **13b:** hostile S11, S17 and S18 cases.
   - **05 requirement 2:** basic `WorkspaceStore` method round-trips beyond the specialized pruning/removal cases.
   - **09 requirement 4:** Tauri command registration.
   - **10–12:** view states, refresh gestures, shortcut routing and UI-task duration requirements.
   - **14:** performance-harness coverage for each §5 row.
   - **15 requirements 3–4:** demo coverage and budget tests under slot paths.

   The S15 orphan-sweep stub should also explicitly require the crash between row deletion and unlink. **Fix:** add stubs or explicit executable acceptance hooks in the owning paths. Where 13b’s Rust-only ownership cannot exercise UI/installer behavior, resolve that ownership before freeze.

7. **Minor — [checks/tests/m2s1_checks.rs:6](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-checks/tests/m2s1_checks.rs:6): Fixtures are representative, but grammar boundaries remain uncovered.**  
   Existing expected JSON is correct, including defaults and timeout conversions. Missing fixture cases include commands over 8 KiB, the 1-second lower timeout boundary/zero rejection, check-name length boundaries, and extra keys in a check’s table form. **Fix:** add boundary fixtures or explicitly named parser stubs. Keep oversized-file/non-UTF-8 validation at the byte-loading boundary, since `parse(&str)` cannot receive invalid UTF-8.

8. **Minor — [m2s1_streams.rs:27](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-daemon/tests/m2s1_streams.rs:27): Role-test wording would reject an allowed role.**  
   `non_app_role_cannot_attach_or_write` contradicts S10’s explicit allowance for **App and Dev**. **Fix:** name and specify the unauthorized-role cases, and require positive App/Dev cases.

9. **Major — [bindings/protocol.ts:1](/home/rodrigo/atrium-wt/M2S1-contract-code/crates/atrium-protocol/bindings/protocol.ts:1): Generated bindings remain stale.**  
   The stated `check-protocol-ts` failure leaves a known integration-check failure. Assigning generation work to 13a does not by itself grant a D-120 exception. **Fix:** regenerate bindings and make necessary mechanical consumer updates in this change, coordinating ownership explicitly. 13a can retain comprehensive exports and serde-shape coverage. I did not rerun the script because it creates a temporary file and this review forbids file creation.

## CRs

- **(a) reject** — freeze `RuleScope::Workspace { workspace_id: WorkspaceId }` and unit `RememberScope::Workspace` now.
- **(b) reject** — freeze `PolicyInput.folder: Option<&'a Path>`, `git_dirs: &'a [PathBuf]`, `workspace_id: Option<&'a WorkspaceId>` now; defer behavior to 06.
- **(c) accept** — freeze `ConfigFile { text: Option<String>, sha256: Option<String>, state: ConfigState }`, `StreamOpened { stream_id: u32 }`, and update payload names `workspace`, `worktree`, `block`, `run`, `op`, `terminal`; freeze `MAX_REMOTE_NAME_BYTES = 64`, `MAX_CHECK_NAME_BYTES = 64`, `MAX_CONFIG_ERROR_BYTES = 256`, `CHECK_OUTPUT_HEAD_BYTES = 1_048_576`.
- **(7) reject** — freeze bindings generated from the final Rust declarations; require `scripts/check-protocol-ts` to pass before merge.