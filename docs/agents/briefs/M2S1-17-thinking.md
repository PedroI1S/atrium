# M2S1-17-thinking: the models' thinking in the transcript

Issue: [PedroI1S/atrium#6](https://github.com/PedroI1S/atrium/issues/6) · Owner: Pedro
Model: Claude Sonnet 5.5 · Reviewer: Gemini 4 Neon `high`, read-only, with screenshots (D-P013)
Go: not needed (D-P009) · Branch: `agent/sonnet/M2S1-17-thinking`, from `dev` · Worktree: `../atrium-wt/M2S1-17-thinking`

## Read first
- `docs/contracts/m2-stage1.md`: §2, §3.4's `agent.rs` (`elapsed_ms`), and M2S1-17's requirements in §8. The contract is the specification. This brief adds only what it leaves to the orchestrator.
- `docs/agents/decisions.md`, D-243.
- `docs/agents/README.md`, the rules for workers.

## Goal
Every numbered requirement of **M2S1-17** in §8, except the live recordings (below).

## Owned paths
The M2S1-17 row of the contract's §2, plus this brief, D-P013 and the handoff. Anything else is another task's. If the contract has to change, write it in the handoff and stop on that point.

## Live recordings (requirement 5)
Pedro runs these, not you: they use real accounts. Don't start a real `claude` or `codex` session.
- Prepare them: in the handoff, give the exact commands for the four recordings (each agent, with and without text), how to scrub them, and which tests read them. Use the repository's own recording tools if it has them.
- Until they exist, cover each case with a synthetic fixture **named as synthetic**.
- Codex's subscription is paused, so its two recordings may stay synthetic. The contract allows that when a provider can't produce one; the handoff must say so.
- Requirement 1 needs proof that a CLI version accepts `--thinking-display`. Without a recording there is none, so leave the list of accepted versions empty and say in the handoff what Pedro's recording has to show.

## Screenshots
List in the handoff the states to capture, in light and dark: closed, open with text, time only, and no time. The verification task takes them.

## Rules
- Tests first. No `M2S1-17` stub stays ignored or `todo`, unless only a live recording can satisfy it; name those in the handoff.
- Recorded inputs stay byte-identical. Expected outputs change only as requirement 6 allows, and the handoff lists each changed file.
- A normalizer never reads a clock.
- Thinking text goes through the same sanitized markdown path as replies. It is untrusted text.
- Write code and tests, and run at most `cargo fmt` and `cargo check` on `atrium-agents`, and the frontend type check (D-123). The handoff lists the commands for the verification task.
- Use your file tools for test data, never a shell heredoc.
- Commit on the branch (`M2S1-17: …`). Never push, open a pull request or merge.

## Done
The handoff says what is done, what isn't, where each requirement's tests are, and what Pedro has to record.
