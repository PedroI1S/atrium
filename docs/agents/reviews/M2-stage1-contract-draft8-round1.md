<!-- Reviewer: GPT-6 Astra via Codex, read-only. Round 1 of draft 8 = agent/orchestrator/M2S1-contract-draft8 e5cab48..18f0bda. 2026-12-13. -->

# M2 stage 1 contract draft 8 review, round 1

## Verdict

**rework** — not ready to freeze. The amendment records the settled decisions, and the mechanical code changes preserve M1 behavior, but the interim macOS connection and replacement rules conflict, M2S1-18 cannot complete within its assigned ownership and dependency boundaries, and CR-27 leaves timing cases and consumer coverage unresolved. These are implementation-contract gaps, not objections to the adopted decisions.

## Findings

1. **Major — Interim macOS handshake and replacement behavior contradict S16.**  
   [m2-stage1.md:787](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:787) permits connecting after `Unsupported`, but line 792 requires a verified pid and forbids fallback; line 795 requires verification again before `replace`. There is no verified daemon in the interim state. “Keep M1’s connection behaviour” also needs a precise boundary: M1’s [upgrade.rs:93](/home/rodrigo/atrium-wt/M2S1-contract-draft8/app/src-tauri/src/upgrade.rs:93) sends a pid-directed signal on macOS, which S16 explicitly prohibits.  
   **Fix:** specify the interim normal-handshake and replacement branches separately, including protocol 2 and protocol ≥3. Explicitly preserve the no-pid-signal rule, distinguish `Unsupported` from verification failures, and test those branches.

2. **Major — M2S1-18 lacks ownership and ordering for removing the interim behavior.**  
   [m2-stage1.md:82](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:82) assigns only the verifier body, host tests, and an upgrade switch. Its requirement at line 1081 also requires removing Security-page text, owned by 10. The installer and its refusal test belong to 15; [test_install_stable.py:36](/home/rodrigo/atrium-wt/M2S1-contract-draft8/app/scripts/test_install_stable.py:36) explicitly says that test is removed with 18. Yet 18 may finish before either 10 or 15 starts.  
   **Fix:** assign the transition edits and tests explicitly, with ordered ownership transfers, or define a shared capability that drives the Security page and installer correctly regardless of merge order. Include the required private macOS pin representation and bridge/client test changes in that allocation.

3. **Major — The adversarial task can reach its completion gate before its macOS implementation exists.**  
   [m2-stage1.md:948](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:948) gives 13b dependencies on 06, 07a, 07b and 09. Its requirement at line 1062 still covers **every** §4 Test, including macOS S16 rejection cases that deliberately cannot pass before 18.  
   **Fix:** make completion of 13b depend on 18, or explicitly split and assign its Linux and macOS acceptance work. Reflect that dependency in the stated execution order and downstream gates.

4. **Major — The stable-install prohibition is tied to merge timing rather than the revision being installed.**  
   [m2-stage1.md:813](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:813) accepts an arbitrary `<ref>`, while line 822 prohibits macOS installation only “until M2S1-18 merges.” After that merge, the text does not prohibit selecting an earlier revision containing the bypass. A check based solely on the installer’s current revision would satisfy the temporal wording while installing an unverified daemon/client pair.  
   **Fix:** require eligibility checks against the resolved target commit and refuse revisions containing the macOS bypass, even when invoked from a newer checkout. Add that regression case to the installer tests.

5. **Major — Timing semantics do not cover missing boundaries and deterministic replay.**  
   [m2-stage1.md:227](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:227) defines start-to-end duration, and line 1077 includes stopped blocks, but neither specifies what happens when a completion arrives without an observed start, a session ends before completion, or historical reasoning has no duration. The normalizer input currently carries no observation time; [fixture.rs:41](/home/rodrigo/atrium-wt/M2S1-contract-draft8/crates/atrium-agents/src/fixture.rs:41) discards the fixture’s recorded `ms` when replaying. Reading a clock inside the normalizer would make replay-dependent durations.  
   **Fix:** specify recorded/injected observation-time semantics, independently keyed block timers, missing-boundary behavior, stop/exit closure, and reset across incarnations. Define the UI treatment of unknown duration without inventing zero. Require deterministic replay, interleaving, and restart tests.

6. **Major — M2S1-17 cannot update affected existing golden fixtures.**  
   [m2-stage1.md:81](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:81) grants only `fixtures/agents/**` **additions**. Existing Claude recordings already contain empty `thinking_delta` records—for example `gate-deny-exec.jsonl`. Implementing time-only reasoning changes their normalized output, but the golden harness compares complete event arrays against existing `.events.json` files.  
   **Fix:** assign M2S1-17 the necessary existing golden-output updates, with reviewed diffs and preservation of the recorded inputs.

7. **Major — Markdown export silently loses time-only reasoning.**  
   [export.rs:580](/home/rodrigo/atrium-wt/M2S1-contract-draft8/crates/atrium-core/src/history/export.rs:580) ignores `elapsed_ms` and emits a completed message only when its text is nonempty. Consequently, the new empty-`Inline` reasoning message disappears entirely from Markdown export; textual reasoning also loses its duration. The amendment covers JSONL preservation but assigns no task to this other consumer.  
   **Fix:** specify Markdown’s representation of reasoning duration, including time-only messages, assign the exporter and tests to an owner, and add regression coverage.

8. **Major — Shared S16 test stubs still assign macOS work to 09.**  
   [m2s1_daemon_peer.rs:8](/home/rodrigo/atrium-wt/M2S1-contract-draft8/crates/atrium-host/tests/m2s1_daemon_peer.rs:8) retains `#[ignore = "M2S1-09"]` on cross-platform tests such as sibling acceptance, executable rejection and rebuilt-daemon behavior. A comment assigns their macOS rows to 18, but the executable ownership marker does not. Once 09 unignores them, macOS either fails against `Unsupported` or requires additional gating that the frozen stubs do not express. Bridge/client S16 stubs likewise retain unconditional verification expectations.  
   **Fix:** split platform cases or use explicit platform-specific ownership/ignore markers. Assign interim macOS tests to 09 and completed-verification tests to 18.

9. **Minor — Several new acceptance promises have no test stub or direct regression test.**  
   [m2s1_thinking.rs:7](/home/rodrigo/atrium-wt/M2S1-contract-draft8/crates/atrium-agents/tests/m2s1_thinking.rs:7) covers adapter basics and Stop, but has no stub for requirement 5’s four live-fixture cases and scrubbing. The new export test constructs events in memory; it does not exercise the promised store/reopen/replay or client-cache preservation. There are also no stubs for the interim `Unsupported` connection exception and Security-page disclosure.  
   **Fix:** add named, owned coverage for those promises, alongside the timing and platform cases identified above.

10. **Minor — M2S1-16’s dependency table contradicts its new ownership restriction.**  
    [m2-stage1.md:951](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:951) lists only 01 as a prerequisite, while line 81 says 16 starts after 17 merges. That row also excludes 16-assigned agent paths from 17 immediately, rather than describing a later ownership transfer.  
    **Fix:** add 17 to the dependency table and state when ownership transfers, ensuring 17 can modify the adapter paths needed for thinking before 16 begins.

## Checked and fine

- D-245 and CR-27 accurately record the adopted decisions and Pedro’s open confirmation. The task count is correctly updated to 20.
- The stage gate explicitly requires M2S1-18 before `main` moves. I found no authorized stage-gate route around that requirement.
- Mechanical `elapsed_ms: None` additions preserve existing assertion conditions and serialized M1 event shapes. Old events deserialize with `None`; no stored-event migration is introduced.
- The raw event store and client cache retain completion fields. JSONL folding explicitly preserves `elapsed_ms`, including empty `Inline` bodies.
- The transcript currently drops empty reasoning visually, but M2S1-17 owns that consumer and has an explicit time-only rendering stub.
- No tracked files were changed. The prescribed Cargo test could not start because `/home/rodrigo/.t-contract-draft8-target/debug/.cargo-build-lock` is on a read-only filesystem in this sandbox; no test pass is claimed.
