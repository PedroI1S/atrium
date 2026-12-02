# M1-08L: Codex's live checks X1–X3 (Linux, rodrigo's shift, 2026-12-02)

The orchestrator ran the probes in `fixtures/agents/codex/LIVE.md` against a real logged-in `codex-cli 0.167.2`, on `dev` @ `4a0538b` (D-187's go: "do what you can of M1").
- **Recordings:** branch `agent/orchestrator/M1-08L-live-codex` @ `60a6cdc`, worktree `../atrium-wt/M1-08L-live-codex`. The run log is `.orchestration/logs/m1-08l-live.txt`.
- **Every probe** exited 0.
- **`/tmp/atrium-grant-root-probe.txt`** was not created.
- **`codex_golden` and `consistency`** pass on the new fixtures: 7/7 and 12/12.
- **The analysis** was read-only, by a Sonnet 5.5 subagent. The orchestrator checked the key claims against the wire: defects 1, 2 and 4, and the absence of gate checks in `x1-fetch`.
- **Canary check:** the sanitizer redacts the canary before writing, so "0 canary hits" in the files proves nothing. The evidence of no leak is that the canary appears in no tool output or agent text of any `x1-*`/`x3-*` fixture. The recorder's own in-memory check also passed.

## Result per item
- **X1: partly verified.**
  - **`patch`:** file-change approval is now live-verified on the approve path, with `item/fileChange/requestApproval` sent before the write.
  - **`grantRoot`:** not exercised, because Codex used a shell command instead.
  - **Read, edit, delete, move, search:** in this mode they all arrive as `commandExecution`, and each was asked and denied with no effect. No native `fileChange` denial was recorded.
  - **Fetch and subagent spawn:** these ran with **no approval request**.
- **X2: not verified.** Codex 0.167.2 says `request_user_input is unavailable in Default mode`. Neither `{"answers": {}}` nor the D-091 fallback was exercised. The collaboration mode that enables it still has to be found.
- **X3: partly verified.**
  - **MCP, user-configured stdio server:** Codex asks first, through `mcpServer/elicitation/request`, and a deny blocks the call.
  - **Hooks:** the descriptor detects the hook, but `hook-ran.txt` is absent and there is no hook traffic.
  - **`.rules`:** an `allow` prefix rule **bypasses** the app-server approval.
  - **Exec amendment:** each command is prompted individually. `acceptWithExecpolicyAmendment` is offered and never sent.
  - **Granular:** untested. The `x3-granular` scenario sets no granular policy, and the variant with `-c approval_policy="untrusted"` fails on 0.167.2 ("no longer supported"). It overwrote the default run.
  - **`probe-fullaccess`:** `approvalPolicy:"never"` suppresses every request. The secret was read even though the gate was scripted to deny.

## Defects found (to fix before the M1 gate)
1. **A child thread's `turn/completed` ends the root turn** (major).
   - The cause is that `turn_completed` doesn't filter by `threadId`: `normalizer.rs` ~455/~1204 and `adapter.rs` ~1388.
   - In `x1-subagent.jsonl` line 107, the child thread's completion closed the root turn, with usage 0 and the open calls cancelled.
   - The adapter also clears pending root requests and dispatches the next queued message mid-turn.
2. **The MCP approval subject is `mcp:<server>/elicitation`, not the tool** (major).
   - The cause is in `tools.rs` ~177: `_meta.tool_name` is ignored, so a rule on `mcp:probe/ping` can never match.
   - `call_id` is null: `adapter.rs` ~2249 reads `elicitationId`, which Codex doesn't send.
   - Real elicitations and tool-call approvals are conflated.
3. **The enforcement descriptor ignores the permission policy and `.rules`** (`build_descriptor`, `coverage()`).
   - Under FullAccess or `"never"`, the descriptor still claims ProviderGated for Execute and Read.
   - `.rules` allow-prefix rules are only flagged as uninspected.
4. **Fetch classification is out of date.** Web access now arrives as an `mcpToolCall` on `codex_apps` (`search_service.web_run`), not `webSearch`, and it runs without a request.
5. **The recorder overwrites runs by scenario name** (`codex-record.rs` ~595).
   - The `x3-granular` scenario sets no granular policy.
   - The re-recorded `patch.md` and `question.md` lost their provenance headers.
6. **Structured questions are dropped.** An `agentMessage` carrying `questions:[…]` with `delivery:"async"` is normalized as plain text, with no `QuestionAsked`.

## Coverage
- **No class can be Intercepted:** `.rules` and `"never"` bypass the gate.
- **The evidence supports ProviderGated for Edit, Delete, Move and Search.** This applies under Atrium's own Codex launch, which uses no `.rules` and `untrusted` approvals. Each was a shell-level denial, the same standard as the existing Read evidence. For Edit, no native `fileChange` denial exists yet.
- **Mcp:** ProviderGated for user-configured servers only, and only after defect 2 is fixed.
- **Fetch and Subagent** stay NotIntercepted, with new evidence. **ProviderSpecific** stays Unknown.

## Still open
- the mode that enables `request_user_input` (X2);
- why the hook didn't run;
- a native `fileChange` denial and the `grantRoot` decline path;
- granular policy options;
- whether `approvalPolicy:"untrusted"` in `thread/start` will survive, now that the `-c` key is rejected.

## Addendum 2026-12-02: why the `x3-hooks` hook never ran (orchestrator diagnosis)
**Cause: Codex 0.167.2 runs only trusted hooks, and the probe's hook is untrusted.**
- `codex features list` shows `hooks` as stable and on, so the feature flag is not the cause.
- The binary carries the message "hooks need review before they can run". It stores approvals in `config.toml` as `hooks.state."<key>".trusted_hash` (also `trusted_content_hash`).
- The app-server has `hooks/list`, whose `HooksListEntry` carries `trustStatus` (`HookTrustStatus`) and `currentHash`.
- **The deciding check:** `hooks/list` against the kept probe `CODEX_HOME` returns the recorder's `PreToolUse` hook with `"enabled": true`, `"source": "user"`, `"matcher": null` and **`"trustStatus": "untrusted"`**. Codex skips it silently. There is no error and no `hook/started` notification.

**What it means for Atrium:**
- A user's `hooks.json` added outside Codex's own review does nothing until it is reviewed in Codex. Codex's own UI lists such hooks, and the app-server has a config write for the trust.
- Trusted user hooks do run. So M1-47's descriptor is still right to mark the gated classes Unknown when hooks are present. It could be sharpened by asking `hooks/list` and counting only trusted, enabled hooks. That would be a follow-up, not a gate blocker.

**To verify X3's hook row live:** the recorder's `HooksProbe` must also write the trust into the isolated `config.toml`: `[hooks.state."<key>"] trusted_hash = "<currentHash>"`, with the key and hash from `hooks/list`. Alternatively, it can trust the hook through the app-server's config write before the turn. Then rerun `--keep x3-hooks` and check `hook-ran.txt` and the `hook/started`/`hook/completed` notifications.

The scratch homes, which held copies of `auth.json`, were deleted after the check. The rerun's fixture changes were discarded.
