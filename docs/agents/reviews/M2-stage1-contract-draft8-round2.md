<!-- Reviewer: GPT-6 Astra via Codex, read-only. Round 2 of draft 8 = agent/orchestrator/M2S1-contract-draft8 18f0bda..0035b3a. 2026-12-13. -->

# M2 stage 1 contract draft 8 review, round 2

## Verdict

**approve with fixes** — not ready to freeze. The amendment resolves the substantive timing, export and interim macOS behavior gaps. Three remaining issues concern M2S1-18’s completion ordering, exclusive ownership and stub labels. I found no additional route permitted by the contract for the interim macOS behavior to reach `main` or a stable install.

## Findings

1. **Major — M2S1-18’s acceptance still depends on tasks absent from its prerequisites.**  
   [m2-stage1.md:1107](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:1107) requires checking on a Mac that the Security page and installer respond to the changed constant. Those implementations belong to 10 and 15, but [the dependency table and execution order](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:975) permit 18 immediately after 09 and the demonstration. The shared constants eliminate transition edits, but cannot make these acceptance checks possible before their consumers exist.  
   **Fix:** distinguish start prerequisites from completion prerequisites: 18 may start after 09 and the demonstration, but must wait for 10 and 15 to complete requirement 3. Alternatively, explicitly transfer that integration verification to a later gate with an owner and coverage.

2. **Minor — The new macOS hostile-test file has overlapping path owners.**  
   [m2-stage1.md:66](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:66) assigns `crates/atrium-host/tests/m2s1_*.rs` to 04. [Line 82](/home/rodrigo/atrium-wt/M2S1-contract-draft8/docs/contracts/m2-stage1.md:82) separately assigns the new `m2s1_daemon_peer_hostile_macos.rs` to 18. The wildcard also covers the existing peer tests assigned to 09/18. This contradicts the explicit exclusive-path rule.  
   **Fix:** exclude both daemon-peer test files from 04’s wildcard, leaving their ownership with 09/18 as specified.

3. **Nit — Platform-specific ignore owners and stub-body labels disagree.**  
   For example, [m2s1_daemon_peer.rs:10](/home/rodrigo/atrium-wt/M2S1-contract-draft8/crates/atrium-host/tests/m2s1_daemon_peer.rs:10) assigns the macOS test to 18, but its body still says `unimplemented!("M2S1-09")`. The same mismatch remains in [client tests](/home/rodrigo/atrium-wt/M2S1-contract-draft8/crates/atrium-client/tests/m2s1_client.rs:23) and [bridge tests](/home/rodrigo/atrium-wt/M2S1-contract-draft8/app/src-tauri/tests/m2s1_bridge.rs:44). The ignore attributes now correctly prevent premature macOS execution; the body labels still name the wrong task on that platform.  
   **Fix:** use platform-specific body labels or split the platform stubs so both ownership markers agree.

## Round 1 findings

1. **Fixed** — S16’s interim rule explicitly separates handshake, protocol ≥3 replacement and protocol 2 refusal, and forbids pid signals; contract lines 806–817.
2. **Partially fixed** — named ownership transfers and shared capability constants resolve transition edits; requirement 3 still needs completion dependencies (finding 1 above).
3. **Fixed** — contract line 1084 excludes macOS S16 hostile rows from 13b and assigns them to 18; a dedicated macOS hostile stub exists.
4. **Fixed** — S17 checks the resolved target commit’s constant, including older targets invoked from newer checkouts; installer stubs cover both cases.
5. **Fixed** — contract lines 228–234 define observation clocks, independent timers, end boundaries, unknown duration and incarnation reset; timing/replay stubs cover the specified cases.
6. **Fixed** — line 81 grants existing golden-output changes and the normalizer/fixture-reader paths; requirement 6 preserves recorded inputs.
7. **Fixed** — Markdown export renders durations for textual and empty-`Inline` reasoning; direct regression tests pass.
8. **Partially fixed** — platform-specific ignore attributes and interim tests resolve execution ownership; body labels remain inconsistent (finding 3 above).
9. **Fixed** — fixture, timing, interim connection and Security-page stubs were added; store/reopen, cache and export preservation have direct tests.
10. **Fixed** — 16 explicitly depends on 17, with agent-path ownership transferring after 17 merges.

## Checked and fine

- D-245 and CR-27 carry the adopted decisions consistently. The contract has 20 tasks; the macOS demonstration gates 18, and the stage gate requires 18 before `main` moves.
- Interim macOS behavior distinguishes `Unsupported` from failures, preserves authenticated daemon self-stop for protocol ≥3, and sends nothing to protocol 2.
- Target-commit eligibility prevents a newer installer from installing an older revision containing the bypass.
- M2S1-17’s implementation requirements fit its expanded owned paths and have testable outcomes.
- Mechanical completion-field additions preserve existing assertion conditions. `None` retains M1 JSON shapes; old stored events deserialize without migration.
- Empty-`Inline` reasoning survives storage, cache and both exports. Transcript rendering is explicitly assigned to 17 with coverage.
- **Six focused tests passed:** three export tests, store/reopen preservation, client-cache preservation and protocol serde shapes. Full verification and macOS execution were not performed.
- No tracked files were changed; no commit was made.
