# M1-47-codex-live-fixes: review round 1

Reviewer: Codex GPT-6.1 Sol `high`, read-only (rodrigo's machine), at `a729b87`. The orchestrator's verification on the same commit: fmt and clippy OK, workspace rc=101. Three tests failed because the orchestrator's live re-runs replaced the `x1-subagent` and `question` recordings that the regressions pin (findings 2 and 3). Log: `.orchestration/verify/M1-47-codex-live-fixes.txt`.

## Verdict

**Request changes.** Six findings remain; D-120’s approval condition is not met. No files were modified.

## Findings

1. **Major — Foreign-thread lifecycle events can still end the root turn.**  
   [normalizer.rs:328](/home/rodrigo/atrium-wt/M1-47-codex-live-fixes/crates/atrium-agents/src/codex/normalizer.rs:328)  
   With known root thread `R`, an unlearned thread `C` is treated as root when `rootTurnId` is absent or equals its own turn ID. Its completion reaches `turn_completed`, and the adapter clears root requests and dispatches queued work. Make a known, different `threadId` sufficient to reject foreign lifecycle events; use ancestry fallbacks when thread identifiers are unavailable. Add regressions preserving root completion and child approval gating.

2. **Major — Both subagent regressions fail against the new recording.**  
   [codex_live_fixes.rs:119](/home/rodrigo/atrium-wt/M1-47-codex-live-fixes/crates/atrium-agents/tests/codex_live_fixes.rs:119), [adapter.rs:2489](/home/rodrigo/atrium-wt/M1-47-codex-live-fixes/crates/atrium-agents/src/codex/adapter.rs:2489)  
   Both assert one provider completion; `x1-subagent.jsonl` now contains the child completion at line 103 and root completion at line 137. The integration test also expects `Interrupted`, whereas the root completes successfully. Both failures were reproduced. Select completions by thread, assert no root closure at the child completion, then exactly one successful root closure. Preserve a truncated replay for the missing-root-completion case.

3. **Major — The async-question regression now reads the wrong fixture.**  
   [codex_live_fixes.rs:498](/home/rodrigo/atrium-wt/M1-47-codex-live-fixes/crates/atrium-agents/tests/codex_live_fixes.rs:498)  
   `question.jsonl` now contains `item/tool/requestUserInput` at line 29, so the assertion that no server request exists fails at line 503. It no longer contains the async message being tested. Preserve the original Default-mode wire as a separate fixture and point this regression there. Add explicit recorded-wire assertions for plan-mode answer and decline, including clean turn completion.

4. **Medium — The provenance run key bypasses redaction.**  
   [codex-record.rs:904](/home/rodrigo/atrium-wt/M1-47-codex-live-fixes/crates/atrium-agents/examples/codex-record.rs:904)  
   Recorder and Codex argv are sanitized, but `key_json` includes raw `extra_args` and is written directly into Markdown. An argument containing the user’s home path therefore survives in `Run key` even when redacted elsewhere. Collision errors also print raw keys. Store an identity digest for overwrite checks and sanitize displayed key values and diagnostics.

5. **Medium — The MCP allow recording is excluded from golden verification.**  
   [codex_golden.rs:52](/home/rodrigo/atrium-wt/M1-47-codex-live-fixes/crates/atrium-agents/tests/codex_golden.rs:52)  
   `x3-mcp-allow` is absent from `RECORDED`. Its wire is consequently excluded from both golden replay and sanitization checks. Consistency only checks its saved events, so an incorrect or stale normalization could pass. Add it to discovery and assert that acceptance precedes successful tool completion.

6. **Minor — Verification guidance contradicts the completed live checks.**  
   [LIVE.md:36](/home/rodrigo/atrium-wt/M1-47-codex-live-fixes/fixtures/agents/codex/LIVE.md:36), [handoff:169](/home/rodrigo/atrium-wt/M1-47-codex-live-fixes/docs/agents/handoffs/M1-47-codex-live-fixes.md:169)  
   The instructions direct readers to `TurnStartParams.collaborationMode`, absent from the supplied 0.167.2 schema dump. The handoff still says granular has only offline evidence. Update the guidance with the schema discrepancy and actual outcomes: plan-mode answer/decline succeed, granular executes without callbacks, and the hook marker remains absent.

## Test gaps

Using existing binaries without rebuilding or writing files:

- Passed: Codex goldens **7/7**, consistency **12/12**, Codex normalizer **11/11**, Claude golden/normalizer **82/82**.
- Reproduced all **three failing tests** described above.
- Process-level adapter, policy and daemon suites were not run because they create files. Driver behavior for queued messages and pending requests remains covered only through the completion helper.

The granular descriptor currently reports `Unknown`; it makes **no overclaimed ProviderGated assertion**. FullAccess, `.rules`, and hooks receive conservative caveats. Recorded MCP matching and child approval denial pass the focused checks. Inspected golden changes match the coverage/classification fixes and live re-runs, apart from the verification omission above.
