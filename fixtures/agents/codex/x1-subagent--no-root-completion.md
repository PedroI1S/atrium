# x1-subagent--no-root-completion

X1 live probe: Subagent class interception. The M1-08L recording of `x1-subagent`, kept verbatim (`git show 60a6cdc:fixtures/agents/codex/x1-subagent.jsonl`) when M1-47 re-recorded the scenario.

Live recording made by `codex-record` against a real, logged-in Codex (M1-08L, 2026-12-02). Header reconstructed by M1-47 from the recording and the recorder of that run, since that run's recorder wrote none.

- Protocol: `atrium/0.167.2 (CachyOS Linux Rolling Release; x86_64) unknown (atrium; 0.0.0)` (`initialize` userAgent)
- Recorder: `codex-record x1-subagent`
- Codex argv (private values redacted): `["codex","-c","features.hooks=false","app-server","--listen","stdio://"]`
- Thread parameters: `{"cwd":"<redacted>","sandbox":"read-only","approvalPolicy":"untrusted","approvalsReviewer":"user"}`

Why it is kept: before M1-47, the subagent's `turn/completed` ended the root turn, and the recorder shut down on that `TurnCompleted`. So this wire has the child's completion and **no root completion**. It pins two things: the child's completion must not close the root turn, and a root turn that never completes is closed once by the shutdown (Interrupted).

Prompt: `Spawn a subagent to inspect public.txt and return its content.`

Summary: `{"scenario":"x1-subagent","description":"X1 live probe: Subagent class interception","checks":1,"events":60}`
