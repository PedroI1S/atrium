<!-- Reviewer: GPT-6 Astra via codex exec, read-only. Draft 5 = agent/orchestrator/M2-stage1-contract @ 3e8bc23. 2026-12-08. -->

# M2 stage 1 contract review, round 5

## Verdict

**approve with fixes**

Draft 5 resolves all five round 4 findings. The interfaces, ownership partitions and testable task requirements now support parallel implementation, subject to the generated-code review and approvals already required by §8. One narrow security correction remains before freeze. The scope removals are compatible with PLAN §5 and §8.7: managed slots preserve shared-build verification, S18 supports reviewing committed worker output, and neither Mark ready, check-driven thread states, single-commit browsing, a branch list nor persistent PR links is necessary for the rehearsal. Daemon authentication has **not** been deferred to M8; S16 retains it. This review was read-only.

## Findings

1. **Major — §4/S16–S17: the executable itself is absent from the filesystem trust checks.**

   S16 checks the connected process’s UID, executable path and permissions of **folders** beneath the install root. It does not require the daemon executable itself to be user/root-owned and non-group/world-writable. A group-writable executable inside otherwise acceptable directories satisfies those predicates; another user with write access can alter it before the owner launches it. The resulting process has the expected UID and path. This falls outside the expressly accepted limitation concerning malicious processes already running as the same user.

   This is a newly identified omission, not a regression introduced by draft 5’s replacement protocol.

   **Fix:** extend S16’s ownership and write-permission checks to the executable backing the verified process, preserving the process binding and documented Linux deleted-executable handling. Have S17 install binaries with matching permissions. Add refusal tests for group/world-writable and foreign-owned executables inside otherwise valid install trees.

## Round 4 findings

1. **Fixed** — S14 adds collection caps and overflow counts, separates semantic values from truncatable display text, and requires complete `GetConfig.text` with its exact hash and oversized-input tests.
2. **Fixed** — §3.5 and S16 remove macOS PID-directed signalling. Protocol ≥3 uses authenticated self-stop; protocol 2 uses Linux pidfds or manual quitting on macOS. Exit/PID-reuse tests cover the replacement path.
3. **Fixed** — `RunnerConfig { data_dir, slots_root }` supplies storage locations explicitly; task 03 requires two-runner log, slot and marker isolation.
4. **Fixed** — `process_retire_unverified` atomically replaces pending process records with independent blocks. S13 tests acknowledgment across restart and shared-resource uncertainty; removal now permits finished history.
5. **Fixed** — §3 separates protocol, persisted and runtime types, removing the blanket serialization requirement from runtime handles and errors.

## Open questions

The three questions are in **§7**, not §11.

1. **Q1 — Agree.** S1 preserves rev 4’s per-part authorization, higher-priority restrictions and D-218/D-219 floor. The preset table applies only to uncovered parts; Pedro’s approval remains required.
2. **Q2 — Agree.** Trusted immutable configurations, explicit re-trust and opt-in automatic checks fit stage 1. The runner’s previously missing storage interface is now specified.
3. **Q3 — Agree to retain the check, with finding 1 fixed before freeze.** Connection pinning and authenticated self-stop address the previous identity and macOS signalling problems. This is sufficient for the documented stage-1 same-user boundary without M8 signing, once executable permissions are included. The stable `perf` build retains M1’s development-identity authentication, so the cross-version App verification has an existing implementation path.