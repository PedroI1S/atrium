<!-- Reviewer: GPT-6 Astra via codex exec, read-only. Draft 2 = agent/orchestrator/M2-stage1-contract @ 9fcc234. 2026-12-08. -->

# M2 stage 1 contract review, round 2

## Verdict

**rework**

Draft 2 substantially improves the design, but it is not precise enough to freeze and dispatch independently. Push destination binding, automatic Git execution, cleanup recovery, wire limits, and shared interfaces still contain consequential gaps. Removing Mark ready, check-driven thread states, single-commit browsing, the branch picker, configurable shared folders, and persistent PR links is compatible with D-195’s limited stage 1; manual checks, free-text bases, managed build slots, and terminal fallbacks can support the move-in. However, those simplifications do not resolve the remaining correctness issues, and daemon-authentication deferral needs a stronger security justification. This review was read-only; no files were created, edited, or committed.

## Findings

1. **Blocker — §2.4–2.7, §3: shared interfaces still require independent workers to invent contracts.**  
   `ConfigError` and `RunAfter` are defined under `atrium-checks` but used by protocol types, contrary to the dependency direction unless relocated. `RunChecks.thread_id` has no corresponding field in `RunRequest` for manual runs. `may_start` returns `Result<(), String>`, but its comment describes a boolean that holds a run; the text additionally requires configuration mismatch to finish it. Several store records and `WorktreeOp` remain “listed … at freeze,” without complete field definitions.  
   **Fix:** publish the exact shared types, their owning modules, and a distinct start/hold/reject result. Specify persistence-before-execution and callback ordering. Review the generated code contracts before declaring the freeze complete.

2. **Blocker — §2.2, §10: ownership is improved but still incomplete and overlapping.**  
   Workspace rule editing needs `app/src/chat/rule-form.ts`: its current form has only `threadId`, and its scope construction cannot produce `Workspace { workspace_id }`. No task owns it. Tauri module/command registration in `app/src-tauri/src/lib.rs`, host module registration, and inherited benchmark changes also lack explicit owners. M2S1-06 promises Settings security text, while M2S1-10 owns Settings. The blanket ownership of §2.1 still overlaps implementation/test ownership without consistently distinguishing declarations from bodies.  
   **Fix:** assign these concrete integration paths and define explicit exceptions to contract ownership, including individual test bodies and initialization functions.

3. **Major — §6.2: the normative preset procedure is ambiguous about covering Allow rules.**  
   Rev 4 permits covering rules to authorize Store hits and certain Unread parts; current `policy/v4/evaluate.rs` implements that per-part behavior. Draft 2 describes rules as an earlier step, then says Unread asks and places “Store hit” in a table headed “Part (Clear…).” Workers could reasonably implement either unconditional Ask or an early Allow that bypasses later safeguards.  
   **Fix:** retain rev 4’s exact per-part authorization procedure and say explicitly that the new table supplies only otherwise-uncovered preset decisions. Preserve D-218/D-219’s floor and D-220’s recorded exceptions without implying that this task resolves those exceptions.

4. **Blocker — §5.4, §11 Q3: the automatic-read execution boundary is not closed.**  
   `configured_programs(&Repo)` does not establish when configuration is rechecked or how worktree-specific and conditional configuration is covered. A cached `manual_refresh = false` can become obsolete. The trigger rules also permit refresh after a finished Git operation, although the normative table permits only explicit refresh or execution inside a check run. Startup, discovery, diff retrieval, and failure/recovery reads need the same boundary.  
   **Fix:** define one guard for every potentially executing read, evaluated in the relevant worktree’s effective configuration context; fail closed on inspection failure. Enumerate allowed triggers consistently and test configuration changes after initial discovery.

5. **Blocker — §3.2, §5.4: push previews still do not bind the complete destination or effects.**  
   `remote_url` is one redacted string, but a configured remote can push to several URLs. Comparing redacted strings also cannot detect changes removed by redaction. Executing by remote name leaves Git to apply configuration, including automatic tag pushing and submodule recursion. An explicit commit/refspec alone does not constrain those additional effects. [Git configuration](https://git-scm.com/docs/git-config), [Git push](https://git-scm.com/docs/git-push).  
   **Fix:** bind a daemon-held, unredacted execution specification to an opaque preview identifier; either reject multiple destinations or preview all of them. Explicitly disable or reject configuration that broadens the push. Acquire the root write lock before final validation and retain it through execution.

6. **Major — §5.4: the prescribed push does not establish the promised upstream.**  
   `git push --set-upstream <remote> <commit>:<dest_ref>` uses an object ID as its source. Git’s upstream-installation code requires the source to resolve to a local branch reference, so a newly created branch can remain without an upstream, blocking the PR flow. [Git 2.39 implementation](https://raw.githubusercontent.com/git/git/v2.39.0/transport.c).  
   **Fix:** keep the pinned-object push, then explicitly install tracking configuration for the confirmed branch after confirmed success, with branch revalidation and a defined partial-success outcome.

7. **Major — §5.4, §10/M2S1-02: commit selection is improved, but its edge contract contradicts itself.**  
   `--only` correctly excludes unrelated staged content. However, the required tests both accept pathspec-shaped filenames including `-n` and refuse every `FileId` with a `-` prefix. Literal pathspecs can also select directory contents unless the API requires exact file entries. Selected paths’ existing staged content is replaced by their working-tree content, which deserves explicit UI wording. [Git commit](https://git-scm.com/docs/git-commit.html).  
   **Fix:** accept legitimate leading-dash filenames after `--`; reject directory selections if selection means individual files; specify selected-path index effects and bound the exact-selection promise when hooks modify the temporary index. Add staged deletion, staged rename, and partially staged selected-file cases.

8. **Major — §5.4, §7.4: “Skip hooks” does not match `--no-verify`.**  
   `--no-verify` does not suppress every commit hook; notably, `prepare-commit-msg` still runs. Post-operation hooks also remain relevant. The merge hook/program inventory is incomplete. [Git hooks](https://git-scm.com/docs/githooks).  
   **Fix:** either implement actual hook suppression with an explicit hooks-path override or label precisely which hooks are skipped. Make previews and the executable-program table match the chosen behavior.

9. **Major — §5.4, §5.6: merge locking and cleanup do not identify all affected worktrees.**  
   The operation is associated with the source worktree, but merge changes the main checkout. The text does not require the destination to be `Ready`, specify how its cleanup block participates in validation, or identify where an unverified process/lock outcome is stored. `cleaned = false` must make the main checkout’s residue visible, yet the required state mapping is absent.  
   **Fix:** define an operation’s affected worktrees, destination-state preconditions, lock acquisition before preview revalidation, and exact outcome/state updates for both source and destination.

10. **Major — §5.2: recovery still lacks durable ownership evidence for later removal.**  
    Creation identity exists only inside `op`, which is cleared on success. Removal records no directory identity. Consequently, a replacement directory at a formerly owned path is not distinguished before removal. Creation also sets `branch_created: true` before Git creates the branch, while recovery treats that flag as evidence that Atrium created it. Root-wide `git worktree prune` is broader than recovering this operation.  
    **Fix:** retain ownership identity beyond creation, validate it before destructive removal, distinguish branch intent from demonstrated creation, and scope recovery cleanup to records Atrium can identify.

11. **Major — §5.3, §9: managed slots need collision, isolation, and capacity rules.**  
    Slots use only eight hex digits of a workspace ID, without a marker-mismatch or collision policy. Their cache location is independent of `ATRIUM_HOME`, so stable and development daemons do not necessarily have isolated build slots. Concurrency changes and multi-root workspaces have no defined arbitration when root configurations disagree. The three-build move-in also omits D-211’s `CARGO_BUILD_JOBS=8` requirement.  
    **Fix:** namespace slots by daemon home and full workspace identity, validate existing markers and paths, define resizing/root precedence, and include the required build-job limit.

12. **Blocker — §5.3, §5.6: unverified cleanup blocks the worktree but not the shared slot or repository.**  
    A surviving check process can continue using a slot while the runner assigns that slot to another worktree. A surviving Git process can affect the common repository while writes proceed from another worktree. Blocking only the original worktree does not contain either conflict.  
    **Fix:** quarantine every affected resource—slot and repository write domain as applicable—until cleanup is verified or explicitly acknowledged. Persist that quarantine across restart.

13. **Blocker — §5.4–5.6: process completion regresses M1’s cleanup ordering.**  
    The new sequence says wait, reap, then clear the record. Existing `supervise::terminate` explicitly requires preserving the unreaped leader until group termination, including when the leader exits naturally but descendants remain. Unrecorded Git reads can execute filters; an eight-second timeout in the daemon does not survive a daemon crash. Fingerprinting also writes temporary index/object data, undermining the blanket rationale that reads hold no locks.  
    **Fix:** reuse M1’s verified group-completion lifecycle on normal exit as well as cancellation. Record reads that can spawn programs, or provide an equivalent crash-safe supervisor. Specify the spawn-to-record crash window and registration-failure cleanup.

14. **Major — §2.6, §5.5: terminal cleanup is not fully defined for natural exit and recovery.**  
    The session boundary is a substantial improvement, but natural shell exit merely ends the terminal; it does not require cleaning remaining jobs. Recovery describes methods on a live `Pty`, without a recorded-session recovery interface. The hangup sequence reuses an initial group list even though jobs may create another group during the grace period.  
    **Fix:** define natural-exit cleanup, recorded-session recovery, repeated enumeration, and safe identity handling before signalling. Verify remaining session members before releasing the terminal record or reporting successful cleanup.

15. **Major — §5.1–5.2, §5.6: recovery can overwrite safety states.**  
    Recovery first sets `CleanupUnverified`, then recovers worktree intents to `Ready`/`Failed`, checks locks, and runs discovery. These rules have no precedence, so a later phase can erase an earlier block. `AcknowledgeCleanup` unconditionally transitions to `Ready`, even if the directory is missing or a lock remains.  
    **Fix:** define independent health flags or an explicit precedence table. Acknowledgment should clear only the acknowledged condition and recompute availability.

16. **Major — §3.3, §5.3: “current” still overstates available evidence.**  
    The normative predicate does not explicitly require non-`None` fingerprints, despite Appendix A claiming fingerprint failure cannot yield current. There is no watcher, and manual-refresh roots deliberately retain old observations, so the latest `GitSummary.tree` may not describe current files. Changes to the main config are likewise detected only at specified reads.  
    **Fix:** require successful fingerprints and distinguish “matches last observation” from freshly validated current state. Invalidate or mark unknown after known edits and configuration changes; use wording that remains true between refreshes.

17. **Major — §5.3: inbox ordering remains incomplete under concurrent runs.**  
    “Any newer finished run” does not define newer by enqueue order, start order, or finish order. A slow earlier failure can set the badge after a later run has already finished and cleared it, because the set rule checks only the thread’s turn. Superseded or cancelled runs can also clear a failure without new verification.  
    **Fix:** define a durable run ordering and an atomic latest-applicable-result rule, including exactly which terminal outcomes clear a failure.

18. **Major — §3.7, §5.5: terminal replay does not establish a safe reconstruction boundary.**  
    Reset followed by an arbitrary ring suffix can start inside UTF-8 or an escape sequence when no early newline exists. A newline itself does not prove escape-parser ground state. Replaying a suffix also does not restore terminal modes or screen state discarded before the ring.  
    **Fix:** choose and document either reconstructable terminal state or explicitly approximate replay with safe parser boundaries and a user recovery action. Define the atomic ring-snapshot/live-output handoff.

19. **Major — §3.7: control priority can still starve streams and events.**  
    Per-ID coalescing limits duplicate pending updates but does not guarantee that the control lane becomes empty. Multiple IDs or repeated `StreamInputDropped` notifications can keep it continuously populated, defeating the stated one-frame fairness test.  
    **Fix:** bound control traffic and define scheduling fairness across all three lanes, while reserving priority for essential responses. Coalesce dropped-input counters and test sustained control traffic.

20. **Blocker — §3.7–3.9: response truncation has no complete wire representation or recovery path.**  
    Legal state can exceed eight MiB: the worktree limit alone allows 16,384 records, each with a path up to 1,024 bytes. Yet the snapshot has no `omitted` fields or pagination, and `ListCheckRuns` returns a bare vector. Omitting records can permanently hide actionable state. `MAX_GIT_OUTPUT_BYTES` also promises `truncated`/`omitted` for return types that contain neither.  
    **Fix:** define bounded response envelopes with paging or another complete resynchronization mechanism, snapshot consistency, and per-result overflow behavior. Apply limits to update messages as well as command responses.

21. **Major — §3.7, §3.9, §5.4–5.5: the ten-second command deadline remains unimplementable as specified.**  
    An eight-second limit per Git subprocess does not bound a command that performs several reads. `GetCommitInfo` additionally probes `gh`; root validation and refresh involve multiple operations. Terminal close must also complete bounded cleanup or return a handle.  
    **Fix:** define an overall command deadline and cancellation propagation, or make these operations asynchronous. Distinguish command timeout from operation completion and preserve unknown-outcome handling.

22. **Major — §4, §5.3, Appendix A: log retention and active-run retention remain unspecified.**  
    Appendix A says streams hold files open across pruning, but §4 does not contain that rule. The capped head/tail log’s live-follow behavior is undefined as its tail changes. Pruning “runs past” the retention limit does not exclude queued/running runs, although the queue can exceed twenty runs for one worktree.  
    **Fix:** retain active runs, define ordered replay/follow semantics for capped logs, specify stream behavior across pruning, and state how removed runs affect inbox references. Correct Appendix A to match the normative text.

23. **Major — §3.2, §7.2–7.5: several retained UI promises still lack returned data.**  
    The creation dialog must list `post-checkout`, but there is no creation-preview API. The PR title defaults to the last commit’s subject, absent from `CommitInfo`. Inbox cards need failing-check details and log excerpts, while thread summaries carry only a run ID and there is no direct run lookup.  
    **Fix:** add the minimal daemon-returned data and lookup paths or remove those particular defaults/previews. Keep inspection out of the frontend.

24. **Major — §9, §11 Q4: authentication deferral is justified by a broader threat than the proposed check addresses.**  
    Current client code verifies socket ownership/privacy and peer UID, then trusts `Welcome` or `Incompatible`; it does not authenticate the daemon executable. M1 explicitly acknowledges same-user compromise, but also says peer checks raise the bar and protects Atrium’s files from intercepted writes. The ability of an already-unconfined process to replace binaries does not make socket impersonation and fabricated UI/confirmation state equivalent. Preview recomputation helps only when performed by the intended daemon.  
    **Fix:** retain a bounded development/stable daemon identity check before trusting either handshake outcome, with an authenticated upgrade path. Alternatively, require an explicit security exception that describes the impersonation risk; “the move-in doesn’t need it” is insufficient. This is additional hardening beyond M1’s existing reverse-direction checks, not a claim that M1 already implemented mutual authentication.

25. **Major — §8–10: the final integration gate still has circular and incomplete acceptance work.**  
    M2S1-15 must complete the rehearsal to pass its DoD, but the rehearsal candidate is cut only after every task has merged. The orchestrator spike may identify changes outside M2S1-16’s Claude-only paths, with no escalation/ownership rule. Performance coverage is improved, but the check-output row still lacks a reproducible producer/timing specification, and inherited harness modifications have no owner.  
    **Fix:** separate implementation-task acceptance from candidate rehearsal, assign required spike follow-ups before declaring “go,” and finish the remaining benchmark fixtures and ownership.

## Round 1 findings

1. **Partially fixed** — §2.4–2.7 supplies substantial interfaces; type ownership, run attribution, and hold/reject semantics remain unresolved.
2. **Partially fixed** — §2.2 assigns sessions and major integration work; rule-form, registration, benchmark, and shared-file ownership gaps remain.
3. **Partially fixed** — §6.2 resolves containment and prohibited defaults; covering-rule precedence needs exact preservation.
4. **Partially fixed** — §5.4 adds an execution policy and §6.4 improves privacy wording; configuration freshness and read-trigger coverage remain open.
5. **Partially fixed** — §5.4’s `--only` fixes excluded staged files; selection edge cases and contradictory filename tests remain.
6. **Partially fixed** — previews pin commit/ref, but §5.4 does not bind all effective destinations or suppress additional push effects.
7. **Partially fixed** — both merge tips, untracked blockers, and honest `cleaned` outcomes are added; destination-state and cleanup mapping remain incomplete.
8. **Partially fixed** — §5.2 fixes root-owned ancestors and records creation intent; durable removal identity and branch-creation evidence remain insufficient.
9. **Partially fixed** — removing arbitrary shared paths/Clear is scope-compatible; managed slots still need isolation, collision, and quarantine rules.
10. **Partially fixed** — removing check-driven thread states is scope-compatible; the replacement inbox projection still has result-ordering gaps.
11. **Partially fixed** — §5.3 adds complete-run and endpoint checks; failed fingerprints and stale observations can still misrepresent “current.”
12. **Fixed** — §5.3 preserves manual requests, explicitly supersedes automatic ones, and §5.2 consistently refuses removal while work is active.
13. **Partially fixed** — immutable run snapshots, defaults, preparation, and refusal cases are specified; `may_start` still cannot distinguish hold from rejection.
14. **Partially fixed** — per-process records and structured cleanup are added; lifecycle ordering and shared-resource quarantine remain unsafe.
15. **Partially fixed** — session-wide terminal cleanup and job-control tests replace the group-only assumption; natural exit and recorded-session recovery remain incomplete.
16. **Partially fixed** — new stream IDs and close semantics resolve much ambiguity; replay boundaries and log-pruning semantics remain incomplete.
17. **Partially fixed** — input bounds and per-window routing are specified; strict control priority still lacks a fairness guarantee.
18. **Partially fixed** — response caps are added, but snapshot/list omission fields and complete retrieval are absent.
19. **Partially fixed** — most removed UI promises are scope-compatible; creation hooks, PR subject, and inbox result lookup remain unsupported.
20. **Partially fixed** — lossless IDs and primary comparison endpoints are specified; symlink rendering, `Full` context, and unavailable merge-base behavior still need exact outcomes.
21. **Partially fixed** — operation IDs, cancellation targeting, and error mapping improve writes; compound reads still violate the claimed overall deadline.
22. **Partially fixed** — durability and recoverable pruning improve; live capped logs, active-run retention, and stream/pruning behavior remain unspecified.
23. **Partially fixed** — isolated stable installation resolves the original default-path conflict; authentication was deferred rather than resolved.
24. **Partially fixed** — §8 restores inherited gates and adds useful measurement boundaries; remaining fixtures and harness ownership need completion.
25. **Partially fixed** — adapter follow-up and policy dependencies are added; rehearsal acceptance remains circular and spike follow-up scope is incomplete.

## Open questions

1. **Disagree as written; agree with the intended presets** — preserve rev 4’s covering-rule semantics explicitly, retain D-218–D-220, and obtain Pedro’s approval for the corrected table.
2. **Agree in principle** — main-checkout configuration, content-hash trust, immutable execution snapshots, and opt-in automatic checks fit stage 1; resolve start/hold/reject semantics before freezing.
3. **Disagree as written; agree with the conservative direction** — disabling automatic reads for configured programs is reasonable, but the guard must cover effective per-worktree configuration, configuration changes, and every read trigger.
4. **Disagree with unconditional deferral to M8** — code signing strengthens identity, but does not make earlier daemon verification pointless. Keep bounded authentication for the move-in or record an explicit, accurately scoped security exception.