<!-- Reviewer: GPT-6 Astra via codex exec, read-only. Draft 4 = agent/orchestrator/M2-stage1-contract @ 4479cb2. 2026-12-08. -->

# M2 stage 1 contract review, round 4

## Verdict

**rework**

Draft 4 substantially improves the contract, but remaining cross-task and recovery ambiguities prevent freezing and parallel dispatch. Removing Mark ready, check-driven thread states, single-commit browsing, the branch list, configurable shared folders and persistent PR links is compatible with PLAN §5 and §8.7: managed slots still support verification, and S18 now supports reviewing committed external-worker output. Daemon verification has **not** been deferred: S16 retains it, appropriately, although its macOS signalling guarantee needs correction. The numbered task requirements are generally testable; the findings below concern frozen interfaces and promises, not demands for more intra-task prose. This review was read-only; no files were created, edited or committed.

## Findings

1. **Major — §3.4–3.5, S14, §5: the blanket size rule still does not establish a complete, safe wire contract.**

   S14 says every vector has a cap in §5, but `MergePreview.blockers`, for example, has no specified count or aggregate-byte cap. Consequently, the “largest legal instance” remains undefined for that response. The blanket instruction to cut every oversized string at a character boundary also applies to semantic inputs and identifiers—not just display text. Truncating a path, ref, configuration value or `FileId` is not an acceptable substitute for validating it.

   **Fix:** enumerate the remaining collection limits and overflow behavior. Distinguish inputs and lossless identifiers, which must be rejected when oversized, from explicitly truncatable display fields. Specify that `GetConfig.text` returns the complete accepted configuration bytes, with its configuration-size limit, so trust always covers what was displayed. Test oversized semantic inputs as well as worst-case serialized responses.

2. **Major — §3.5 `VerifiedDaemon::signal`, S16: macOS signalling is not actually bound atomically to the verified process.**

   The connection check now correctly uses the socket’s pidfd or audit token, rejects fabricated handshake PIDs, and removes the lock-file fallback. However, the macOS signal implementation is explicitly “re-identify, then kill.” The verified process can exit between those operations; the subsequent PID-directed signal is not protected by the earlier audit-token check. Current `app/src-tauri/src/upgrade.rs` already documents this residual window. S16’s statement that upgrade signalling happens “only through” the pin overstates what the proposed macOS implementation provides.

   **Fix:** separate connection authentication from signal-target guarantees. Either provide a signalling mechanism bound to process identity, avoid PID-directed replacement signalling on macOS, or explicitly document the residual race for Pedro’s decision. Add a test covering exit/replacement between revalidation and signalling, rather than only between connection and inspection.

3. **Major — §3.5 `Runner`, §3.6, S8 and S15: the runner’s storage location is not supplied through its frozen interface.**

   The runner owns log writing, and logs must go under `data_dir/checks/...`. Its constructor receives only `sink`, `recorder` and `slots_root`; neither `RunRequest` nor `RunSink` supplies the log directory. The slot namespace also depends on the canonical data directory and its marker. Independently implementing tasks 03 and 07a therefore requires an unstated agreement about global path discovery or directory derivation.

   **Fix:** freeze an explicit runner configuration carrying the canonical data directory or log root and the slot-cache root, with their respective meanings. Test two runners using distinct data directories in the same process, verifying log and slot isolation.

4. **Major — §3.5–3.6 and S13: acknowledging cleanup uncertainty has no complete durable process-record lifecycle.**

   `ProcessRecorder.clear` is allowed only after verified-empty cleanup. A process intent with no identity therefore remains recorded after recovery declares it unverified. `AcknowledgeBlock` removes only one block, while startup processes every remaining process row again. The contract does not specify how acknowledgment prevents the same uncertainty from being recreated on restart, or how the process row eventually stops preventing resource removal. Blocks also lack an explicit association with the process record that caused them.

   There is a related disagreement: `WorkspaceStore.remove_root` refuses if **any** run, git operation or terminal belongs to the root, whereas S13 refuses only queued/running activity and unresolved records. The former makes retained history prevent removal.

   **Fix:** define durable acknowledgment/disposition of process records, preserving independently unresolved root, worktree and slot blocks. Specify when a record can be retired without claiming verified cleanup, and reconcile the store removal predicate with S13. Test acknowledgment followed by restart, multiple uncertain processes sharing resources, and removal with finished history only.

5. **Minor — §3 introduction and §3.5: serialization requirements incorrectly include runtime-only types.**

   “All” types below must implement `Serialize`, `Deserialize` and feature-gated `specta::Type`. That includes `GitCtx` with `Instant` and `CancelToken`, `VerifiedDaemon` with a retained kernel handle, and `GitError` with `io::Error`. These are runtime interfaces, not serializable protocol declarations.

   **Fix:** restrict the blanket derive rules to the applicable protocol and persisted data types. Explicitly exempt runtime handles, contexts and errors, and identify any persisted representation separately before generating the frozen code.

## Round 3 findings

1. **Fixed** — §3.3 relocates `RunConfig`/`CheckDef`; §3.5 defines the missing repository, cancellation and process-attribution types.
2. **Fixed** — §2 assigns `inbox.ts`, `upgrade.rs` and peer helper bodies, and separates frozen DDL from migration application.
3. **Fixed** — §3.5 specifies both fingerprints, nonblocking output, `wake`, and fail-closed handling of `updated` errors.
4. **Fixed** — S9 applies hook suppression to automatic ref mutations and explicitly tests interrupted recovery with marker hooks.
5. **Fixed** — S4 rejects destinations subject to another rewrite, terminates option parsing, and tests chained rewrites and contacted destinations.
6. **Partially fixed** — S16 fixes connection pinning, handshake binding and fallback removal; macOS upgrade signalling still has the race described above.
7. **Fixed** — S17 provides dedicated versioned install roots on both platforms, consistent with S16’s accepted path shapes.
8. **Partially fixed** — serialized diff budgets, status overflow, streamed snapshots and active-run envelopes are added; remaining collection limits and semantic-string handling need correction.
9. **Fixed** — S3 establishes the common write domain and locked `expected_head` validation, including unborn HEAD.
10. **Partially fixed** — S13 preserves overflow blocks and refuses removal around unresolved activity; acknowledgment/record retirement and the store predicate remain inconsistent.
11. **Fixed** — §3.6 persists `verdict_seq`; S12 updates it transactionally and tests restart plus pruning.
12. **Fixed** — S18 adds discovered-worktree bases and explicit base selection; §6 and task 15 exercise committed worker output.
13. **Fixed** — §3.7 freezes TOML shapes, ordering, timeouts, selections, defaults and valid/invalid fixtures.
14. **Fixed** — the undefined cloud-sync notice is explicitly removed; it is unnecessary for the move-in.

## Open questions

The three questions appear in **§7** of draft 4, rather than §11.

1. **Q1 — Agree**, subject to Pedro’s approval: S1 preserves rev 4’s per-part authorization and the D-218/D-219 floor; the preset table applies only to uncovered parts.
2. **Q2 — Agree**: trusted immutable snapshots and opt-in automatic checks fit stage 1; resolve the runner storage interface before dispatch.
3. **Q3 — Agree to retain daemon verification; disagree with the unqualified signalling guarantee.** The connection identity check is appropriate for stage 1’s documented same-user trust boundary, without M8 signing. Correct or explicitly accept the macOS signal race before calling the complete upgrade mechanism sound.