# M1-47-codex-live-fixes: fix what Codex's live checks found (X1–X3)

Model: Claude Opus 5.5, as a Claude Code subagent on rodrigo's plan · Reviewer: Codex GPT-6.1 Sol `high`, read-only (D-124)
Go: D-189 (rodrigo: "do what you can of M1") · Branch: `agent/opus/M1-47-codex-live-fixes`, cut from `agent/orchestrator/M1-08L-live-codex` (`dev` plus the live recordings) · Worktree: `../atrium-wt/M1-47-codex-live-fixes`

## Background
The orchestrator ran `fixtures/agents/codex/LIVE.md`'s probes against a real `codex-cli 0.167.2`. Read the analysis in `docs/agents/reviews/M1-08L-live-codex.md` first; it cites the wire lines. The recordings are in `fixtures/agents/codex/` on your branch: `patch`, `question`, `x1-*`, `x2-question-decline`, `x3-*` and `probe-fullaccess`, each with `.jsonl`, `.events.json` and `.md`.

## Goal
Fix defects 1–6 of that analysis. Then update `coverage()` to what the recordings support, and make the recorder able to re-run what is still open. **Every fix comes with a test built from the recorded wire.** Replay the checked-in `.jsonl` through the normalizer and adapter tests the way `codex_golden` and `consistency` do; don't invent protocol shapes.

1. **Child-thread turn completion.** `turn/completed` (and any other turn- or thread-scoped notification) for a thread other than the session's root thread must not end the root turn, clear its pending requests or dispatch the next queued message. Read `x1-subagent.jsonl`: `rootTurnId`, `threadId`, and the root's missing completion. Decide from the protocol how a subagent's events map: they are either attributed to the subagent call or ignored. A root turn that never completes is handled by the existing timeout and interrupt paths. Add a regression from `x1-subagent.jsonl`.
2. **The MCP approval subject.** For `mcpServer/elicitation/request` with `_meta.codex_approval_kind == "mcp_tool_call"`, the subject is `Mcp { server, tool: _meta.tool_name }`, and `call_id` ties to the `mcpToolCall` item if the wire allows it. Read what the request carries. Any other elicitation (a real request for user input) is not a tool-call approval: route it as a question if the protocol allows, or decline it safely, and record the choice in the handoff. Add a regression from `x3-mcp.jsonl`: a rule on `mcp:probe/ping` must match.
3. **The enforcement descriptor.** `build_descriptor` and `coverage()` must reflect the session's permission policy: under FullAccess (`approvalPolicy: "never"`, `danger-full-access`), Codex sends no approval requests, so no class is ProviderGated. They must also reflect `.rules` and user hooks found in `$CODEX_HOME`: an `allow` prefix rule bypasses approval for what it covers, as `x3-rules` shows, so Execute can't claim ProviderGated without a caveat. Use the existing descriptor fields. If a field is missing, write a change request in the handoff rather than changing `atrium-protocol` silently.
4. **Fetch classification.** Map web access as Codex 0.167.2 sends it: `mcpToolCall` on server `codex_apps`, for example `search_service.web_run`, as seen in `x1-fetch.jsonl`. Keep `webSearch` for older versions. Fetch stays NotIntercepted, since no request is sent. Give its evidence as `x1-fetch`.
5. **The recorder** (`crates/atrium-agents/examples/codex-record.rs`):
   - don't overwrite a run that has a different argv; for example, suffix variant runs;
   - make `x3-granular` actually set a granular approval policy, if 0.167.2's `thread/start` supports one (read the app-server schema the recorder can dump, or the CLI's help);
   - drop or replace the `-c approval_policy="untrusted"` variant, which 0.167.2 rejects;
   - keep the provenance header in the `.md` files: protocol version, argv, thread params. The re-recorded `patch.md` and `question.md` lost theirs.
6. **Structured questions.** An `agentMessage` carrying `questions: [{title, options}]` with `delivery: "async"` should become `QuestionAsked`, if Atrium can answer it through the protocol. If it can't, keep it as text and say why in the handoff. Find the mode that enables `request_user_input` (X2). Look at `turn/start` and `thread/start` parameters for a collaboration or plan mode in the schema, and add a recorder option for it. The orchestrator re-runs `question` and `x2-question-decline` live afterwards.

**Coverage.** Update `coverage()` and its evidence to match the analysis's "Coverage" section:
- Edit, Delete, Move and Search become ProviderGated, under Atrium's own launch, which uses `untrusted` approvals and no `.rules`;
- Mcp becomes ProviderGated for user-configured servers, after fix 2;
- Fetch and Subagent stay NotIntercepted;
- ProviderSpecific stays Unknown.

Cite each fixture by name.

## Owned paths
- `crates/atrium-agents/src/codex/` and its tests, `crates/atrium-agents/tests/codex_*.rs`, `crates/atrium-agents/tests/consistency.rs` (Codex rows only), and `crates/atrium-agents/examples/codex-record.rs`.
- `fixtures/agents/codex/`: you may re-sanitize with `--resanitize all`, but never hand-edit a recorded `.jsonl`. You may also update `LIVE.md`.
- The handoff `docs/agents/handoffs/M1-47-codex-live-fixes.md`.
- **Not yours:** `atrium-protocol`, `atrium-core`, the daemon and the app. Write a change request if you need them.

## Rules
- Follow the worker rules in `docs/agents/README.md`. Under D-123, run only `cargo fmt --all`, `cargo check --workspace --tests` and `cargo clippy -p atrium-agents --tests --examples -- -D warnings`. No `cargo test`: the orchestrator verifies.
- **Never run `codex` live.** Never read `~/.codex`. The orchestrator does the live re-runs.
- Never put test data in shell heredocs. Never read real credential paths. Commit in small steps. Never push, merge or switch branches.
- You can't run the tests, so derive each expectation from the recorded wire, never from what the code returns.

## Definition of Done (the orchestrator's verification)
- [ ] fmt, workspace clippy, and `cargo test --workspace --no-fail-fast` clean; `codex_golden` and `consistency` pass on every fixture.
- [ ] The orchestrator re-runs the open probes live (X2 in the found mode, a granular run, `x3-hooks` with `--keep`) and records them.
- [ ] Codex review: approve with no findings (D-120).
