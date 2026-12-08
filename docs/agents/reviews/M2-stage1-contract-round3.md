<!-- Reviewer: GPT-6 Astra via codex exec, read-only. Draft 3 = agent/orchestrator/M2-stage1-contract @ b114e02. 2026-12-08. -->

# M2 stage 1 contract review, round 3

## Verdict

**rework**

Draft 3’s narrower contract method is appropriate, and many round 2 findings are fixed. Removing Mark ready, check-driven thread states, single-commit browsing, the branch picker, configurable shared folders and persistent PR links is compatible with PLAN §5’s stage 1. However, the remaining problems affect frozen interfaces, security promises and the move-in itself—not merely unspecified intra-task implementation. Parallel dispatch would still require workers to resolve conflicting contracts. Daemon identity checking should remain, but S16 is not sound enough as written. This review was read-only; no files were created, edited or committed.

## Findings

1. **Blocker — §2, §3.5–3.6: shared types still violate the dependency contract.**  
   `RunRecord` in `atrium-core` contains `RunConfig`, declared under `atrium-checks`, although core explicitly depends on neither new crate. `Repo`, `RepoInfo`, `WorktreeEntry` and `CancelToken` are used across task boundaries without definitions or an identified existing import. Git methods receiving only a path also lack an explicit way to supply the root/worktree identity required by `ProcessOwner`; this matters especially for discovery before registration.  
   **Fix:** relocate shared execution-record types to an allowed owner, complete the missing declarations, and define process-attribution context. Review these resolved interfaces in the generated contract code before freezing.

2. **Major — §2, §8: concrete ownership gaps and one schema overlap remain.**  
   `app/src/chat/inbox.ts` contains exhaustive `Record<InboxReason, …>` tables that must change for `ChecksFailed`, but has no owner. Existing upgrade signalling lives in `app/src-tauri/src/upgrade.rs`, outside task 09’s paths despite S16’s upgrade requirement. Platform identity helpers may require changes to `atrium-host/src/peer.rs` or the permitted macOS unsafe module, neither assigned for this work. The schema is orchestrator-owned and frozen, while task 05 must “write migration 0002.”  
   **Fix:** assign these integration paths and distinguish writing the frozen migration from implementing and testing its application.

3. **Major — §3.5, §8/M2S1-03: runner callback requirements conflict.**  
   The frozen `RunSink` order contains only a final fingerprint, while task 03 requires two fingerprints. It also says each callback is awaited, although `output` is synchronous. Hold recovery names block-removal and store-writable events without defining their runner notification mechanism. Persistence failures in `updated` have no specified effect on execution.  
   **Fix:** freeze a consistent callback sequence with both fingerprint observations, define output delivery semantics, identify the wake mechanism, and specify fail-closed behavior when persistence cannot complete. Test cancellation and storage failure across those boundaries.

4. **Major — §4/S9: the automatic execution allowlist is not program-free as written.**  
   `branch` and `update-ref` can invoke `reference-transaction` hooks. S9 allows them without user action, but attaches its hook suppression to “reads,” leaving recovery ref mutations ambiguous. Git explicitly documents hooks on reference updates. [Git hooks documentation](https://git-scm.com/docs/githooks#_reference_transaction)  
   **Fix:** prescribe hook-disabled invocations for every permitted automatic ref operation, or remove those operations from the allowlist. Separate recovery mutations from reads, and test interrupted creation/removal recovery with a reference-transaction marker installed—not only ordinary startup.

5. **Blocker — §4/S3–S4: passing the expanded URL back to Git does not fully bind the destination.**  
   Git applies URL rewriting to literal URLs too. A configuration can rewrite `first:` to `second:` during `remote get-url`, then rewrite the supplied `second:` URL to `third:` during push. Recomputing the same `PushSpec` does not detect this second interpretation. The prescribed argv also lacks `--` before a repository argument whose leading characters are unrestricted. [Git URL rewriting documentation](https://git-scm.com/docs/git-config#Documentation/git-config.txt-urlltbasegtinsteadOf)  
   **Fix:** execute through a configuration context that cannot reinterpret the bound destination, or conservatively reject configurations that do so. Terminate option parsing and validate the repository argument. Test chained rewrites, explicit push URLs, option-shaped destinations and equality between the previewed and contacted destination.

6. **Blocker — §4/S16: daemon identity is not bound safely to the connected process.**  
   S16 obtains a PID and then inspects that PID’s executable, without the process pinning already required by M1’s reverse-direction verification. Current `atrium-host/src/peer.rs` explicitly uses `SO_PEERPIDFD` on Linux and an audit token on macOS to avoid PID substitution. The lock-file fallback is not an independent authenticator, and S16 does not require the handshake’s `daemon_pid` to equal the verified socket peer before upgrade signalling.  
   **Fix:** bind inspection to the connection’s process identity, retain that binding through the handshake and upgrade decision, and reject mismatched handshake PIDs. Treat lock data only as corroborating lifecycle information. Define replacement handling without falling back from failed peer verification to a claimed path. Add peer-exit/PID-reuse and fabricated-handshake tests.

7. **Major — §4/S16–S17: the macOS stable layout contradicts identity and retention requirements.**  
   S16 assumes an app commit folder beneath a dedicated install root. S17 instead installs to the fixed `~/Applications/Atrium Stable.app`, with the marker in its parent. That makes `~/Applications` the apparent trust root, admits unrelated descendants named `atriumd`, and supplies no commit-folder layout for retaining three versions or accepting an older stable daemon.  
   **Fix:** specify one versioned layout on macOS, with a dedicated trust root and a launcher or application entry point. Test two retained versions, an unrelated sibling application, upgrade and pruning against that exact layout.

8. **Blocker — §3.2–3.4, §4/S14–S15, §5: legal responses still exceed or contradict the wire contract.**  
   A 4 MiB file diff can expand far beyond 8 MiB when represented as many `DiffLine` objects; source-byte limits do not bound serialized JSON. Several strings and vectors remain uncapped, including conflict paths and notices. `MAX_GIT_OUTPUT_BYTES` applies to status, but `GitSummary` has no truncation representation. `ListCheckRuns` promises at most 20 records while S15 retains active runs and the queue permits 32, potentially all for one worktree.  
   **Fix:** define serialized-byte-aware truncation and field caps, an honest status-overflow outcome, and a run-list envelope covering retained finished plus active runs. A “largest legal instance” test needs actual finite limits and defined overflow behavior to test.

9. **Major — §3.2, §4/S3–S7: write serialization and commit revalidation are incomplete.**  
   Only push and merge explicitly acquire the root write lock. Commit, branch creation/deletion and worktree operations can therefore invalidate a preview after its locked revalidation unless they participate in that same lock. `CommitRequest.expected_head` has no corresponding acceptance requirement or mismatch behavior. These are Atrium’s own concurrent operations, not the documented external-process race limitation.  
   **Fix:** define the common write domain and require every relevant mutation to acquire it. Specify `expected_head` validation under that lock, including unborn HEAD, and test conflicting App requests.

10. **Major — §3.4–3.6, §4/S13, §5: resource removal and quarantine overflow are unresolved.**  
    `RemoveRoot` and `RemoveWorkspace` have no requirements for live processes, queued runs or outstanding blocks; their store methods merely promise to archive threads. Removing their records can destroy the mapping needed to quarantine a recovered check’s root and workspace slot. Separately, stopping new spawns at 64 blocks does not handle already-running processes that subsequently need additional blocks.  
    **Fix:** refuse removal while dependent activity or unresolved cleanup exists, or specify a durable tombstone lifecycle retaining recovery identities. Define fail-closed overflow behavior that preserves every affected resource even when the block cap is reached.

11. **Major — §3.6, §4/S12: the verdict watermark has no durable representation.**  
    S12 compares against the worktree’s “last verdict seq,” but neither `WorktreeRecord` nor the schema includes it. Deriving it solely from retained runs is insufficient: pruning can remove the newer verdict while an older run remains active, allowing that older result to become applicable later.  
    **Fix:** persist the highest applicable verdict sequence independently of run retention, update it atomically with inbox changes, and test restart plus pruning before a slow older failure finishes.

12. **Major — §6, §8/M2S1-02 and M2S1-11: Changes cannot review committed worker output in the promised move-in.**  
    The rehearsal discovers externally created worker worktrees. `SinceBase` is restricted to owned worktrees, and `Uncommitted` compares against HEAD. A worker that has committed its finished task therefore presents no task diff through either supported mode. This is distinct from removing single-commit browsing: the move-in still needs a branch/task comparison.  
    **Fix:** support an explicit comparison base for discovered worktrees, or another minimal committed-change comparison usable by Changes. Add a rehearsal fixture where an external worker commits before review.

13. **Major — §3.5, §8/M2S1-03 and M2S1-15: the configuration file contract is missing.**  
    Rust output types and a defaults list do not establish TOML section names, string versus table check definitions, timeout units, preparation syntax, ordering, or the placement of worktree and merge settings. These choices cross the parser, configuration UI and move-in configuration tasks. PLAN supplies a basic example, not the expanded grammar.  
    **Fix:** freeze the accepted TOML shapes with representative valid and invalid fixtures. Define base/default selection and how omitted check selections become a complete run.

14. **Minor — §8/M2S1-07a: one acceptance requirement refers to an undefined list.**  
    “Set `cloud_synced` (the four folders, plus Documents and Desktop on macOS)” never identifies those four folders in draft 3.  
    **Fix:** enumerate the recognized locations and matching rules, or remove this notice from stage 1.

## Round 2 findings

1. **Partially fixed** — §3 relocates protocol types and adds attribution/start decisions; `RunConfig` still violates dependency direction and shared definitions remain incomplete.
2. **Partially fixed** — §2 assigns most previously missing paths; inbox integration, upgrade/identity helpers and migration ownership remain unresolved.
3. **Fixed** — S1 explicitly preserves rev 4’s per-part authorization, D-218/D-219 and the recorded D-220 exceptions.
4. **Partially fixed** — S9 removes automatic content reads, but its purported program-free ref operations need explicit hook suppression.
5. **Partially fixed** — S3–S4 add opaque previews, locking and bounded push effects; destination reinterpretation remains possible.
6. **Fixed** — S4 explicitly installs tracking after confirmed success and reports `upstream_set: false` on partial success.
7. **Fixed** — S5 resolves leading-dash names, directory selections, selected staging effects and the hook exception, with relevant tests.
8. **Fixed** — The misleading Skip hooks option is removed; S5 states that hooks run.
9. **Fixed** — S6 binds merge to Main, checks destination blocks and records unclean outcomes as `MergeResidue`.
10. **Fixed** — S7 retains `LeafId`, records branch creation only after success, prohibits broad pruning and requires crash-step safety tests.
11. **Fixed** — S8 defines namespace markers, mismatch refusal and resizing; §6 includes `CARGO_BUILD_JOBS=8`.
12. **Partially fixed** — S13 adds root and slot quarantine, but resource removal and block-cap overflow can undermine its durability.
13. **Fixed** — S13 explicitly restores M1’s unreaped-leader lifecycle, records reads and fails closed on missing identity.
14. **Fixed** — S10 and §3.5 require natural-exit cleanup, repeated session enumeration and recorded-session recovery.
15. **Fixed** — Independent blocks prevent recovery-state overwrites; acknowledgment clears only the selected condition.
16. **Fixed** — The unsupported “current” verdict is removed; failed fingerprint observations produce `None`.
17. **Partially fixed** — S12 defines enqueue ordering and applicable outcomes, but lacks a durable verdict watermark.
18. **Fixed** — Terminal replay is removed; S10 explicitly provides a fresh screen and an earlier-output notice.
19. **Fixed** — S14 replaces strict control priority with a 4:1:1 service schedule and coalesces dropped-input reports.
20. **Not fixed** — Lower record counts do not bound expanded JSON; status overflow and active-run listing remain inconsistent.
21. **Fixed** — S14 establishes an overall deadline, cancellation and asynchronous handling of long operations.
22. **Fixed** — S15 specifies active-run retention, finished replay, live attachment, open-file pruning behavior and disk errors.
23. **Fixed** — Unsupported preview/default promises are removed; inbox details use existing `attention_detail`.
24. **Partially fixed** — S16 retains verification, but its process binding, fallback and macOS trust-root layout need correction.
25. **Fixed** — §6 separates rehearsal from task acceptance; §8 assigns spike follow-ups and benchmark ownership, and supplies the missing producer fixture.

## Open questions

1. **Q1 — Agree**, subject to Pedro’s approval: S1 now preserves rev 4 and the D-218/D-219 floor while limiting the new table to uncovered parts.
2. **Q2 — Agree in principle:** trusted snapshots and opt-in automatic checks fit stage 1; resolve the shared configuration and runner contracts before dispatch.
3. **Q3 — Agree to retain the check; disagree that S16 is sufficient as written.** A bounded identity check can support the move-in without waiting for M8 signing, but it must authenticate the connected process, bind upgrade actions to it and use a dedicated, consistent install root.