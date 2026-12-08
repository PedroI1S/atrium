<!-- Reviewer: GPT-6 Astra via codex exec, read-only. Draft 6 = agent/orchestrator/M2-stage1-contract @ 1d267d2. 2026-12-08. -->

# M2 stage 1 contract review, round 6

## Verdict

**approve with fixes**

One security specification gap remains in S16’s new macOS executable check. Fix it before freeze; the remaining interfaces, ownership across the 18 tasks, limits and testable requirements support parallel dispatch, subject to §8’s approvals and generated-contract-code review. The scope removals remain compatible with PLAN §5 and §8.7: Mark ready and check-driven thread states are unnecessary for manual verification; S18 covers committed-worker review without single-commit browsing; free-text refs replace a branch list; managed slots preserve shared-build verification without a user-chosen folder; persistent PR links are unnecessary. Daemon authentication **has not been deferred to M8**. I found no additional move-in gap or regression in presets, commit semantics, push/merge binding, S9 or S13. Review was read-only.

## Findings

1. **Major — §4/S16, Appendix A: macOS vnode comparison is not yet bound to the pinned process.**

   Matching device/inode is useful, but plain `proc_pidinfo(pid, PROC_PIDREGIONPATHINFO, address, …)` takes a numeric PID, not an audit token or process-generation constraint. A prior `SecCodeCopyGuestWithAttributes` lookup does not bind that subsequent query. Apple’s implementation distinguishes ordinary PID queries from generation-checked queries. The region flavor also inspects an addressed mapping; it does not automatically identify the main executable. [Apple libproc implementation](https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.c), [Apple kernel implementation](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/proc_info.c).

   Consequently, the stated sequence does not establish Appendix A’s claim that the metadata belongs to the audit-token process. “Never by reopening the path” also contradicts the macOS instruction to open the file named by `SecCodeCopyPath`.

   **Fix:** explicitly require generation validation around the region inspection, tied to the socket’s audit token, with refusal on disappearance, exec or mismatch. One implementation route is to bracket inspection with `PROC_PIDUNIQIDENTIFIERINFO` checks against the token’s PID version; its availability/private API implications must be verified for the supported macOS versions. [Apple’s macOS 11-era declarations](https://github.com/apple-oss-distributions/xnu/blob/xnu-7195.81.3/bsd/sys/proc_info.h). Require identification of the main executable mapping, complete valid vnode metadata, and device/inode equality with the **same open descriptor** whose ownership and mode are checked. Replace the contradictory wording with “never trust pathname metadata alone.”

   Add tests for exit/PID reuse **between Security lookup and region inspection**, an executable replaced at the same path, and missing or wrong-region metadata. Demonstrate the successful path on macOS before freezing this mechanism. Authenticated self-stop remains sound and needs no change.

## Round 5 finding

**Partially fixed** — S16 adds executable ownership/mode checks, Linux checks the running file through `/proc/<pid>/exe` with the pidfd re-check, and S17 installs 0755 user-owned binaries with refusal tests; the macOS process binding remains incomplete as described above.

## Open questions

The three questions are in **§7**, not §11.

1. **Q1 — Agree:** the preset table fills only uncovered parts and preserves rev 4’s per-part authorization, higher-priority restrictions and D-218/D-219 floor; Pedro’s approval remains required.
2. **Q2 — Agree:** trusted configuration snapshots, explicit re-trust and opt-in automatic checks fit stage 1 and its move-in.
3. **Q3 — Agree to retain authentication; disagree that the current macOS specification is freeze-ready:** fix finding 1 and verify it on macOS. With that correction, connection verification and authenticated self-stop are sufficient for the documented stage-1 boundary without M8 signing.