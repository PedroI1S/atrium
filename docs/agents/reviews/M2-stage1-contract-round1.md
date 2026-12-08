<!-- Reviewer: GPT-6 Astra via codex exec, read-only. Draft 1 = agent/orchestrator/M2-stage1-contract @ 5a4e9f3. 2026-12-08. -->

# M2 stage 1 contract review, round 1

## Verdict

**rework**

The scope broadly follows D-195: local merge and optional PR creation fit stage 1, and the major stage-2 features remain deferred. However, this draft is not precise enough to freeze. Security semantics conflict, several promised operations lack protocol or persistence support, the checks state machine cannot establish reliable readiness, and essential integration paths have no owner. The move-in goal is appropriate, but the implementation contracts and acceptance criteria need another pass. This review was read-only; no files were created or changed.

## Findings

1. **Blocker — §2.3, §3, §4: essential interfaces remain unspecified.**  
   `WorkspaceStore` has no methods; `RunRequest`, `RunError`, `RunnerConfig`, `ChecksPolicy`, `WorktreeConfig`, and `GitConfig` lack complete definitions. Workers cannot independently implement the store, runner, and daemon against these interfaces. `PolicyInput` gains folder information but no explicit workspace identity for matching workspace rules.  
   **Fix:** freeze the complete shared signatures, types, defaults, validation, errors, and lifecycle contracts before dispatch. Review the resulting code contracts as part of the freeze, rather than leaving these decisions to implementation.

2. **Blocker — §2.2, §10: ownership leaves critical integration work unassigned and overlaps elsewhere.**  
   Current `crates/atrium-daemon/src/sessions.rs` constructs both `SessionGateConfig` and `SessionConfig` with `cwd: self.home.clone()`. No task owns that file. Daemon initialization, recovery, notification wiring, module registration, app entry-point integration, settings/rules UI, and dependency/license changes also lack sufficiently explicit ownership. M2S1-15’s `app/scripts/*.py` overlaps M2S1-14’s benchmarks; M2S1-13a’s promised derives touch files excluded from its task-table ownership. M2S1-14 must write a report it does not own.  
   **Fix:** assign every integration path, narrow overlapping globs, and explicitly reserve shared-file edits to an integration owner or frozen function-level partition.

3. **Blocker — §5.4, §6.2, §11.1: preset semantics contradict each other.**  
   §5.4 says repository-config writes ask in every preset except FullAccess; §6.2 exempts Trusted too. “Every Clear part” under Trusted includes writes outside the worktree, so that difference is substantial. `WorkspaceSettings.default_preset: Preset` also permits FullAccess despite the prohibition on making it a default. The normal-preset containment rule does not explicitly establish how symlink targets, moves’ source/destination paths, or nested git metadata are handled.  
   **Fix:** publish one normative verdict table, preserve rev 4’s higher-priority decisions and D-218, define canonical containment, and reject prohibited default presets in daemon validation. Obtain Pedro’s approval for the exact resulting behavior.

4. **Major — §5.4, §6.1–6.4: automatic git reads introduce an insufficiently bounded execution exception.**  
   The draft explicitly permits clean filters during reads/fingerprinting. Those reads run automatically after agent edits, independently of `auto_checks`. A configured filter can invoke a script that Normal permits an agent to edit inside the worktree. Protecting `.git/config` therefore does not prevent changes to the executed code. The statement that nothing leaves the machine except explicit push/PR is also incompatible with checks, filters, hooks, terminals, and provider sessions.  
   **Fix:** explicitly decide and approve the automatic-read execution boundary, either suppressing these programs or documenting and controlling the exception. Enumerate executable config surfaces for every operation, including worktree creation and merge, and replace the absolute privacy claim with an accurate one.

5. **Blocker — §3.2, §5.4, §7.4: commit selection does not constrain what gets committed.**  
   `git add -- <selected paths>` followed by ordinary `git commit` includes previously staged changes outside the selection. Unchecking a staged file can still commit it. `--` prevents option parsing but does not make Git pathspecs literal. Failure and cancellation also leave unspecified index changes.  
   **Fix:** define selected-file commit semantics against an existing index, use literal path handling, and specify index preservation or the exact visible failure residue. Add cases for pre-staged excluded files, pathspec-shaped filenames, hook failure, and cancellation.

6. **Blocker — §3.2, §5.4, §6.4: push confirmation is not bound to the operation executed.**  
   `PushRequest` contains neither the confirmed branch/head nor destination URL/ref. The daemon recomputes those later, so the confirmation can describe a different push. Remote strings and refs lack validation; excluding `--force` alone does not define all accepted destination/refspec behavior.  
   **Fix:** define a daemon-produced push preview and execution preconditions binding source commit, branch, remote destination, and destination ref. Restrict remote/ref inputs and reject changed previews. State the outcome when cancellation or connection loss occurs after a remote may have accepted the push.

7. **Major — §5.4: merge’s “nothing changed” guarantee is stronger than its preconditions and recovery.**  
   The request pins the source tip but not the destination tip. The main checkout may contain untracked files. Hooks, merge drivers, cancellation, timeout, and an unsuccessful abort are not reconciled with the unconditional clean-state promise.  
   **Fix:** bind both tips, define handling of untracked files and executable merge configuration, and specify outcomes for conflict, abort failure, cancellation, and timeout. Report uncertain or incomplete cleanup honestly instead of returning `Conflict` with “nothing changed.”

8. **Major — §5.1–5.2: worktree path and recovery rules are internally incomplete.**  
   Requiring every existing path component to be user-owned rejects normal absolute paths whose ancestors include root-owned `/` and `/home`. Recovery relies on recorded device/inode values absent from the schema. Ownership of an existing registration is inferred from path and branch without a persisted creation identity. Removal recovery does not retain the requested branch-deletion policy.  
   **Fix:** define a valid trusted-ancestor rule, destination reservation and symlink handling, and persist operation intent plus the identities required for safe recovery. Never infer permission to delete a replacement directory or branch solely from its name.

9. **Major — §3.1, §5.3, §7.7: shared-folder deletion lacks a safety contract.**  
   `shared_dir` accepts an arbitrary absolute path, while Settings promises a Clear button. There is no Clear command, ownership marker, protected-path exclusion, symlink rule, or cross-workspace exclusion. Two workspaces can also share the same directory while separate queue limits allow concurrent use.  
   **Fix:** define managed-directory ownership and safe clearing, reject dangerous destinations, and coordinate runs and clearing by canonical shared-directory identity. Specify whether D-211 concurrency uses independent build directories or deliberately shares one.

10. **Blocker — §3.5, §4, §5.3: the checks state machine is not implementable as specified.**  
    The transition rules describe `ChecksFinished` from `Idle`/`Ended`, although a queued run has already moved the thread to `ChecksRunning`. Returning to the previous session state and remembering “marked ready since its last turn” require state absent from both the schema and the current pure `next_state(current, pending, input)` API. Late results from earlier turns can affect a later idle turn.  
    **Fix:** define a complete transition table and persisted readiness/run context, including incarnation, turn, active run identity, prior session state, and late-result rejection. Preserve M1’s unverified-cleanup precedence.

11. **Major — §3.3, §5.3: a successful run is not sufficient evidence of current readiness.**  
    `stale` only compares two fingerprints surrounding a run. A file can change after completion while the badge remains passed. Equal endpoint fingerprints also do not establish that files stayed unchanged throughout execution. After marking ready, a later subset run could satisfy the broad “Passed and not stale” rule without running the full definition of done.  
    **Fix:** separate successful execution from validity for the current tree. Bind readiness to the complete required check set, config hash, thread generation, and tested fingerprint; invalidate it on relevant changes. State the concurrency limitation of endpoint fingerprints explicitly.

12. **Major — §5.3: queue coalescing can erase explicit user intent.**  
    A new request replaces a queued run’s trigger, thread, and selected checks. An automatic request can consequently replace a manual run or `MarkReady` request, and several threads sharing one worktree can overwrite each other’s attribution. Cancellation also conflicts with §5.1–5.2: those sections refuse removal while checks exist, whereas §5.3 says removal cancels them first.  
    **Fix:** define trigger precedence, which requests may coalesce, superseded-run notifications, thread attribution, and one removal/cancellation policy.

13. **Major — §5.3, §6.3: trust and configuration execution need an exact snapshot contract.**  
    Checking that the current file is trusted does not establish whether a queued run executes the configuration originally requested or a newly trusted revision. Defaults for absent policy/runner keys are missing. `prepare` has no defined timeout, result entry, output cap, or retrieval name. Missing configuration, an empty selection, and fingerprint failure have no complete outcomes.  
    **Fix:** bind each run to immutable parsed bytes and a hash, define mismatch behavior, and specify all defaults and special cases. Model preparation with the same bounded lifecycle and reporting as checks.

14. **Major — §4, §5.3–5.5: process persistence and cleanup do not support the promised concurrency.**  
    `processes` has primary key `(owner_kind, owner_id)`, with git processes keyed by worktree, but reads may overlap writes and other reads on that worktree. `Git` exposes no process-recording callback. Check runs with unverified cleanup have no structured cleanup field, yet may leave processes alive while later runs resume.  
    **Fix:** give each process/operation a unique identity, specify registration and clearing order, and expose structured cleanup results. Prevent conflicting work until cleanup is verified or the user explicitly resolves the uncertainty.

15. **Major — §2.3, §5.5, §10/M2S1-04: terminal cleanup assumes one process group covers an interactive shell.**  
    Interactive job control can place foreground and background jobs in groups different from the shell’s group. Testing only a `sleep` grandchild does not establish cleanup of those jobs. The PTY test also promises that an unpolled reader cannot block a child while assigning buffering to the daemon.  
    **Fix:** define the supported terminal process/session cleanup boundary, test actual foreground and background jobs on both platforms, and move continuous-draining acceptance to the component that owns the reader and buffer.

16. **Major — §3.7, §5.5: stream resynchronization has no unambiguous byte boundary.**  
    `StreamLagged` leaves the stream attached while reattachment replays its ring; replacement, queued old frames, replay/live ordering, and duplicate bytes are unspecified. Arbitrary ring truncation may start inside UTF-8 or terminal escape state. For checks, replaying stored head-plus-tail bytes is not an ordinary continuous byte stream.  
    **Fix:** define stream replacement and replay boundaries, offsets or generations, terminal reset/reconstruction behavior, and explicit omitted-output markers. Specify behavior when logs are pruned while being streamed.

17. **Major — §3.7, §6.5: bounded output does not bound input or preserve scheduling guarantees.**  
    No terminal-input queue limit or stalled-PTY behavior is defined. “Input never lost” cannot hold indefinitely for a non-reading shell without backpressure or rejection. Workspace/status/output-counter updates all use the priority control lane and can starve other lanes. A 64 KiB quantum cannot preempt a larger frame already being written.  
    **Fix:** specify bounded input flow control, per-window stream authorization, control-update coalescing, and frame sizes consistent with the fairness promise. Test a non-reading PTY, stalled windows, and simultaneous event/control floods.

18. **Major — §3.7–3.8: legal state can exceed the existing wire envelope.**  
    `SubscribeWorkspaces` returns one unpaginated object containing all workspaces, worktrees, terminals, and latest runs. The current wire limit is 16 MiB; configured maxima and uncapped discovered worktrees/thread lists do not ensure that snapshot fits. Rendered `FileDiff` JSON can also substantially exceed its source-byte limits.  
    **Fix:** provide paginated or chunked snapshots with a consistency boundary, cap serialized responses, and define truncation or paging for expanded diff data. Bound discovered records, retained terminal records, and other unbounded collections.

19. **Major — §3, §7: several UI promises have no daemon API or returned data.**  
    Missing pieces include branch lists, commit history and subjects, `gh` availability, editable branch names, deferred-config notices, shared-directory size/Clear, terminal child status, and the stored PR URL. `SetFocus` currently accepts only a thread ID, so it cannot express focus on a discovered worktree without a thread.  
    **Fix:** add the required commands and response fields, or remove the corresponding stage-1 UI promises. Keep filesystem and Git inspection in the daemon.

20. **Major — §3.2, §5.4: diff semantics are unresolved for ordinary repositories.**  
    `SinceBase` uses “the base ref,” although §5.2 freezes `base.commit`. Main and discovered worktrees have no defined base. Unborn HEAD, root commits, detached worktrees, conflicts, symlinks, and lossy filename collisions lack deterministic behavior. A lossy display path cannot reliably identify the original file for `GetFileDiff`.  
    **Fix:** define exact comparison endpoints and fallbacks, plus a lossless file identifier or a clearly disabled action for unsupported names. Specify full-file and truncation behavior independently of display labels.

21. **Major — §3.7–3.8, §5.4: error, cancellation, and timeout contracts are incomplete.**  
    `GitError` variants lack a complete wire mapping; “result marked truncated” has no representation for many Git results. `CancelGitOperation` targets an entire root through a worktree ID and may cancel an unrelated operation. The existing Tauri bridge’s ordinary command deadline is 10 seconds, versus up to 10 minutes for commit.  
    **Fix:** define operation IDs, progress and terminal outcomes, precise error mappings, and bridge deadlines or asynchronous operation handles. Specify unknown-outcome reconciliation without automatic retries. Also resolve stdin `/dev/null` versus commit/PR stdin payload exceptions.

22. **Major — §4: durable projections and log lifecycle need additional specification.**  
    Terminal dimensions/title, worktree recovery metadata, readiness context, and the last PR field have no stated persistence representation. Filesystem log deletion cannot be atomic with a SQLite transaction merely by occurring in the “same writer step.” Disk-full behavior during output writes, restart cleanup of orphaned logs, and snapshots’ relationship to check logs are unspecified.  
    **Fix:** enumerate durable versus transient fields, define projection consistency, and use a recoverable log-pruning protocol with explicit disk-error and backup behavior.

23. **Major — §6.5, §9.1: daemon authentication and stable installation need a compatible lifecycle design.**  
    Exact sibling-path matching conflicts with connecting a newly installed app to an older stable daemon in a commit-specific directory. Authentication only “after Welcome” does not cover the `Incompatible` replacement path. Development guards conditional on an answering default socket do not enforce the stronger promise that every development run uses `ATRIUM_HOME`.  
    **Fix:** specify authenticated reconnect, mismatch, and upgrade flows, including trusted installation identities and platform path resolution. Enforce development-home isolation before any default-path access, even when no daemon is running.

24. **Major — §8, §10/M2S1-14: performance acceptance is not yet reproducible for every row.**  
    Several new p95 budgets omit sample counts and precise start/end boundaries. Queue-to-spawn under 200 ms is impossible when capacity is occupied unless queue waiting is excluded. The 100 MB terminal test does not say whether all bytes must render or dropped output counts as throughput. The inherited 1,000-event reconnect workload and ten-thread streaming gate need explicit inclusion alongside terminal traffic.  
    **Fix:** define fixtures, repetitions, timing boundaries, rendering/drop criteria, and memory accounting for every row. Preserve M1’s per-launch memory acceptance and D-111/D-196 frame interpretation. Assign the inherited Linux reruns and regression harness changes explicitly.

25. **Major — §9–10: the task graph does not guarantee move-in readiness.**  
    M2S1-01 may identify adapter changes, but no implementation task owns them and no downstream dependency requires their completion. M2S1-07a does not depend on policy task 06 despite workspace session wiring. The rehearsal is required before the gate using a stable build of `main`, while stage-1 code reaches `main` only after that gate. Routing is otherwise broadly consistent with the stated driver overrides.  
    **Fix:** make the orchestrator spike an explicit readiness gate, assign any required adapter work before move-in, correct dependencies, and distinguish rehearsal with an immutable stage candidate from installation of signed-off `main`.

## Open questions

1. **Disagree as written:** Normal is a reasonable default, but reconcile Trusted/git-directory behavior, canonical containment, and the prohibition on FullAccess defaults before approval.
2. **Agree in principle:** main-checkout commands, content-hash trust, and opt-in automatic checks are appropriate; bind execution to exact trusted bytes and address automatic Git-program execution separately.
3. **Agree:** minimal local merge belongs in stage 1, provided its confirmation, cleanup, and failure guarantees are made precise.
4. **Agree:** one root per thread keeps stage 1 bounded and supports the stated move-in workflow.
5. **Agree in principle:** sibling worktrees and `atrium/` branches fit the project; fix ancestor validation, collision handling, and recovery identity.
6. **Agree in principle:** a separate stable perf build fits D-200/D-202; define candidate rehearsal, upgrade identity, and unconditional development isolation.
7. **Agree in principle:** human Mark ready is a suitable stage-1 trigger; require complete, current evidence and reject obsolete or partial-run results.
8. **Agree:** authenticate the daemon, including incompatible-version and replacement flows; this is more than a sibling-path comparison.
9. **Agree:** keeping worktrees by default is appropriate; removal must retain explicit, recoverable intent.

**Additional decisions needed:** automatic Git-config execution, exact commit-selection semantics, confirmation binding for remote/destructive operations, shared-folder ownership and concurrency, readiness invalidation, and the handling of unverified process cleanup.