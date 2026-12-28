# D-P016: many tasks at once, and Sonnet reviews when Gemini's quota is used up

**2026-12-24, decided by Pedro**, for Pedro's workspace only. It changes `docs/agents/drivers/Pedro.md`.

**His words:** "a gente tá com muito crédito, tá? Então roda quantos subagentes você quiser. E quando acabar o Gemini, o AGI, continua com sessões do Claude, pode rodar o Sonnet como revisor e o Opus como escritor. E pode começar quantas issues você puder em paralelo." ("AGI" is `agy`, Gemini's CLI.)

**Decided:**
- **Any number of tasks and subagents at once.** This replaces the limits of PLAN §8.4 (at most 6 implementers, 1 Opus) on this workspace. What limits them now is the rule that two open tasks never own the same path.
- **Opus writes.** Tasks go to Claude Opus subagents.
- **Gemini 4 Neon still reviews while `agy` has quota.** When it is used up, a fresh Claude Sonnet subagent reviews, read-only, with the same prompt. This is an exception to the pairing rule (PLAN §8.2: the reviewer is never from the author's provider), and each such review says that it is one.
- **The orchestrator may take free issues:** it assigns an unassigned issue to Pedro and starts it, if the issue isn't labelled `blocked` and shares no owned path with another open task. This replaces "It never assigns an issue to Pedro in order to start it" (D-P009).

**Unchanged:** the task gate (an "approve" with no open findings, and CI green on both systems); workers only write and one verification task tests at a time (D-123), because that limit is the machine's; security-sensitive tasks and Astra launches need Pedro's OK first; contracts, `PLAN.md`, the rules of work, and security, approval and privacy defaults are decided as in `WORKFLOW.md`.

**The orchestrator's reading, not his words:** "quantas issues você puder" is also his OK for the free issues that were open that day and touch security code (#48, #55, #63 and #69), as fixes that change no security or approval default. Later ones need their own OK.
