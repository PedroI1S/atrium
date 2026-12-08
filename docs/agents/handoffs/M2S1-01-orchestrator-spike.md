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
- **Leftovers.** The CLI wrote transcripts of the inner sessions to `~/.claude/projects/-home-rodrigo--t-spike01-live-*`; the driver may delete them. Scratch and build output are in `/home/rodrigo/.t-spike01/`. No processes are left running.

## For verification
Nothing to run for the Definition of Done: no production code changed. To rebuild the spike:

```
env CARGO_TARGET_DIR=/home/rodrigo/.t-spike01/target CARGO_BUILD_JOBS=8 cargo build --release --manifest-path spikes/m2s1-orchestrator/Cargo.toml
```
