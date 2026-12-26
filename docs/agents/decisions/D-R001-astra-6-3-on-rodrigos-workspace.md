# D-R001: GPT-6.3 Astra on rodrigo's workspace

2026-12-18 · decided by rodrigo

**Decided:** on rodrigo's workspace, GPT-6.3 Astra (`gpt-6.3-astra`, released 2026-12-11) takes the place of Astra in PLAN §8, with a larger role:
- it writes complex tasks on the first attempt;
- it is the escalation for tasks written by Claude or Gemini, and the read-only design analysis before any escalation round;
- it reviews Claude- or Gemini-written work on complex tasks, contracts and security boundaries, and does the architecture gate review.

Sol, Sonnet and Neon keep the ordinary work. The pairing rule doesn't change: Astra's work is reviewed by Claude or Neon. The details are in `docs/agents/drivers/Rodrigo.md`, "Models on this workspace". `scripts/agent-run` gains two optional variables, `CODEX_EFFORT` and `CODEX_SANDBOX`.

**Why:**
- **M2S1-02:** Sol took three rounds, and each one fixed its findings and brought new majors. The escalation round (Opus, then Gemini after an Astra design analysis) closed them.
- **M2S1-04:** Sol's reviews found real defects in Opus's work round after round. A stronger reviewer on the first round of such tasks costs less than many rounds.
- **The model:** OpenAI presents 6.3 Astra as its most capable model for coding and long end-to-end work, with about three times the Codex usage of its predecessor. That makes it affordable for more than gates.
- **Limits:** it still uses much more of the plan than Sol, and OpenAI's own evaluations saw it go past its scope. So it is kept for the tasks where a wrong answer costs most, and its diffs are checked against the owned paths after every run.

Sources: OpenAI's announcement and model pages (learn.chatgpt.com, "GPT-6.3 Astra" and "Models"), and a news report on the Codex update (beinsure.com), read 2026-12-18.
