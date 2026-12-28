# synthetic-background-subagent (claude)

- Recording: `synthetic`. No program ran: the records were written for M2S1-16, in the shape and order of the spike's evidence (`spikes/m2s1-orchestrator/evidence/live/bg-normal-delay25.json` and `bg-full.json`), shortened. The ids, texts and times are invented.
- What the evidence doesn't show, and is assumed here: a subagent that is stopped (`status: stopped`) while its request is open, and the content of the records (the evidence keeps only their fields).
- Gate: Ask for both commands, each bound to turn 0 (no turn).
- Covers: two background subagents ask while the parent is idle, and no turn opens for them. A completion opens and ends turn 2 of the parent; both requests stay open. The first is allowed after that and its call goes on. The second subagent is stopped: its call and request are cancelled, and Claude Code is told `deny`. The first one's completion wakes the parent (turn 3).
- Checked by `tests/claude_background.rs` (`the_synthetic_recording_matches_its_golden_file`) and `tests/consistency.rs`.
