# M2S1-16, part 1: a background worker of Claude Code isn't left hanging

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon while `agy` has quota, else a fresh Claude Sonnet, read-only (D-P016)
Issue: #18 · Branch: `agent/opus/M2S1-16-spike-follow-ups` · Worktree: `../atrium-wt/M2S1-16-spike-follow-ups`

## Goal
An agent that runs Claude Code subagents in the background can work inside Atrium: a subagent's question to the user stays open until it is answered, and the user can talk to the agent meanwhile. This is the part of the spike's change list (`docs/spikes/M2S1-01-orchestrator.md`, "Change list") that lives in the Claude adapter: **changes 1, 2 (the adapter's side), 3a and 4**.

## Owned paths
- `crates/atrium-agents/src/claude/{adapter,normalizer,tools}.rs`
- `crates/atrium-agents/examples/claude-fake.rs` and `crates/atrium-agents/tests/` (the Claude files, and new ones)
- `fixtures/agents/claude/`: new fixtures only, each named and described as synthetic
- `docs/agents/handoffs/M2S1-16-adapter.md`

Not yours: `crates/atrium-daemon` (PR #64 changes `sessions.rs` now; the daemon's side of changes 2 and 7 is a later part), `crates/atrium-core`, `crates/atrium-protocol`, the Codex adapter.

## Read first
`docs/agents/README.md` (rules for workers); the spike's §1, §2 and change list, with "Change 3 in detail"; the evidence in `spikes/m2s1-orchestrator/evidence/live/` (the `bg-*` runs); `docs/contracts/m1.md` §5 (the ledger, turns and bindings); in `atrium-core`, `policy::Ledger` and `gate.rs`, as they are now; in `crates/atrium-daemon/src/sessions.rs`, `expire_turn` on `TurnCompleted`.

The spike was written against an older `dev`. Check each claim against the code before you build on it, and say in the handoff where it no longer holds.

## What must hold
1. **No `can_use_tool` is ever dropped without an answer** while the provider can still read one. When the adapter gives a request up (a turn ends, an interrupt, a withdrawal, the session closes), it answers `deny`.
2. **A background subagent's request outlives the turn of the parent.** A `result` of the orchestrator's turn withdraws the requests of that turn, not those of a subagent that still runs. An Allow given later reaches the subagent. When the subagent ends, is stopped, or the session ends, its open requests are given up as in 1.
3. **Background activity doesn't hold the user back.** Records and requests of a background subagent open no turn of the parent, don't keep `turn_in_flight()` true, and don't delay `SendUserMessage` or `Interrupt`. A completion that wakes the idle parent still opens a turn, as today.
4. **Nothing gets weaker at the gate.** Each call is still decided once, bound to its input hash, and redeemed once. An approval never authorizes another call, another subagent's call, or the same call after it was withdrawn. In doubt a request is refused, never allowed. If the ledger's binding to a turn makes 2 impossible inside the adapter, stop there: write in the handoff which contract change it needs (`m1.md` §5) with the exact text, and do what is possible without it.
5. **3a:** `Monitor` becomes `ToolSubject::Command` with its command line, so the command rules apply. Without a command it stays `Unknown`. The other tools stay as they are (3b is the project owner's decision).
6. **4:** the hook's `cwd` goes into `ToolSubject::Command { cwd }` when it differs from the session's, for every tool that is a command. A `cwd` that is missing or no absolute path counts as unknown, not as the session's folder: find out what the gate does with an unknown one, and take the stricter reading.
7. Output of a run without background subagents doesn't change: the existing `*.events.json` stay byte-identical.

## Tests
With `claude-fake` and synthetic recordings in the shape of the spike's evidence, ordered by events and not by sleeps. At least: the spike's hang (a subagent asks while the parent is idle, a completion ends a parent's turn, then the Allow arrives, and the subagent goes on); the same with Deny; two subagents with one request each, of which one ends; an interrupt and a close with an open request; a user message during background work; a request that arrives right at the `result`. Each fails without its fix.

## Rules
- Edit files with the edit tools only. Never put test data in a shell heredoc. **Never run a real `claude` or `codex`.** Tests use temp folders and a fake `HOME`.
- No push, no merge. Commit on this branch in readable steps.
- **Builds:** `CARGO_TARGET_DIR=/Users/pedro/.t-16 CARGO_BUILD_JOBS=2`. `cargo fmt`, `cargo check` and clippy on `atrium-agents`, and the Claude test files. Delete the folder when you finish.
- If a point needs a path you don't own, write it into the handoff.

## Done
Clippy on `atrium-agents --all-targets` is clean, your tests pass, and the handoff says what holds, what the daemon's part must do (with the exact places in `sessions.rs`), and what you didn't check. Final message: the commits, one line per point of "What must hold", and anything that needs a decision.
