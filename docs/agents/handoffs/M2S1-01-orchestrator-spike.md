# Handoff: M2S1-01-orchestrator-spike

Worker: Claude Opus 5.5, a Claude Code subagent on rodrigo's machine. Branch `agent/opus/M2S1-01-orchestrator-spike`.

## Done
- Report `docs/spikes/M2S1-01-orchestrator.md`, with `## Verdict` first. **No-go today; go after the listed must-items and three driver decisions.** It ends with a 14-item change list, with paths and a suggested owner (M2S1-16, CR or driver).
- Spike crate `spikes/m2s1-orchestrator/`, with its own `[workspace]`, so it is not in `cargo test --workspace`:
  - `live`: real `claude -p` through `ClaudeAdapter` and the real rev 4 `SessionGate`;
  - `replay`: transcript replay through the gate, aggregates only;
  - `probe`: hand-written calls through the gate;
  - `probes/*.jsonl`: synthetic inputs.
- Live runs on Claude Code 2.1.340, sonnet: `sub` × {normal, trusted, full}, `bg full`, `bg-next full`, `bg normal --approve-delay 25`.

## Key findings
- Background completions reach an idle session on their own (about 20 ms after the work ends). Subagent calls use the same hook path and carry `agent_id`/`agent_type`, which the adapter drops.
- **Bug:** a background worker's pending approval is dropped, without an answer to the CLI, when any orchestrator turn ends. The worker hangs. Change 1 in the report.
- Asks per active hour for the whole thread, median: 159 (rev 4 Normal), 149 (S1 Trusted, derived), 145 (FullAccess). D-218 alone causes 72% of them.

## Not done / limits
- Only one orchestrator session exists on this machine, so the rates come from 7 work blocks of it plus 6 subagent transcripts.
- S1 is not implemented: Normal and Trusted are rev 4 stand-ins plus derived columns, as the report explains.
- No daemon was started. The gate ran in-process, with the daemon's ledger calls copied (`resolve` before `ResolveApproval`, `expire_turn` on `TurnCompleted`).

## Gotchas
- **Usage limit.** The first live run hit it (HTTP 429 in a subagent). The normalizer reported the turn `failed`, and the run was discarded.
- **CLI version.** The CLI updated itself (2.1.339 → 2.1.340) mid-spike. Adapter sessions report `partial` (`untested_version`).
- **Leftovers.** The CLI wrote transcripts of the inner sessions to `~/.claude/projects/-home-rodrigo--t-spike01-live-*` (deleted in round 2). Scratch and build output are in `/home/rodrigo/.t-spike01/`. No processes are left running.

## For verification
Nothing to run for the Definition of Done: no production code changed. To rebuild the spike:

```
env CARGO_TARGET_DIR=/home/rodrigo/.t-spike01/target CARGO_BUILD_JOBS=8 cargo build --release --manifest-path spikes/m2s1-orchestrator/Cargo.toml
```

## Round 2

Codex round 1 (`docs/agents/reviews/M2S1-01-orchestrator-spike-round1.md`): 4 major + 1 minor, plus the driver's D-223. All five addressed; the report keeps `## Verdict` first.
1. **D-223.** Round 1's numbers stay, labelled pre-D-223 (§3). `replay` derives D-223 (an Unread command line → non-rememberable Ask in every setting) and adds workflow levels L0–L6 (§3b): L0–L1 are measured line by line through the gate, L2–L6 apply a stated assumption per category. Under D-223, S1 Trusted = FullAccess on this sample. Thread median: 148.5/h as recorded, 74/h with round 1's fixes (it forecast 18/h), 67/h with every workflow fix, and 22/h (5/h bound) only if program rules still authorize Unread (program) under D-223, which is new change 15 for the driver. The preset recommendation is now S1 Trusted, and change 11 is rewritten as rules with their measured effect.
2. **Evidence** in `spikes/m2s1-orchestrator/evidence/`: six sanitized live scenarios (timeline, gate calls, approvals, ledger, acceptance) and `replay-r2.json` (aggregates and input-selection metadata), written by `export_evidence.py`, which refuses home paths, emails and token-shaped strings.
3. **Acceptance.**
   - `replay` exits 2 on bad input. It exits 3 with every rate `"unavailable"` below the minimum sample: 3 blocks of ≥ 15 min, 2 active hours, 300 calls, 2 worker transcripts with ≥ 50 calls.
   - `--accept '<preset> + D-218 + D-223'` checks the driver-approved ≤ 20/h median.
   - `live` exits 1 unless every late approval is redeemed and the completion files exist. The recorded `bg-normal-delay25` run fails that check, as it should.
4. **Change 3** is split:
   - 3a: adapter extraction only (`Monitor` → `Command`);
   - 3b: a CR on m1 §5, rev 4 §1/§6 and S1, with a per-tool table. It keeps the too-large and raw hard-deny checks, which `evaluate_none` lacks today. The report gives paths and tests.
5. **p90** is nearest rank, so the highest of 7 blocks; the explanation is fixed. The orchestrator-own rate now uses the thread's block time (p90 65.6 → 62.9 under rev 4 Normal); the thread values are unchanged.

Also: new probes `probes/unread.jsonl` and `probes/tools.jsonl`. The inner-session CLI transcripts (`~/.claude/projects/-home-rodrigo--t-spike01-live-*`) are deleted. No live re-run was needed: the acceptance check was applied to the recorded summaries.
