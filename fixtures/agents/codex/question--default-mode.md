# question--default-mode

X2: server requestUserInput answer flow, in Codex's Default collaboration mode. The M1-08L recording of `question`, kept verbatim (`git show 60a6cdc:fixtures/agents/codex/question.jsonl`) when M1-47 re-recorded the scenario in plan mode. It pins that an async `agentMessage` question stays text.

Live recording made by `codex-record` against a real, logged-in Codex (M1-08L, 2026-12-02). Header reconstructed by M1-47 from the recording and the recorder of that run, since that run's recorder wrote none.

- Protocol: `atrium/0.167.2 (CachyOS Linux Rolling Release; x86_64) unknown (atrium; 0.0.0)` (`initialize` userAgent)
- Model: `gpt-6.1-sol` (`thread/start` response)
- Recorder: `codex-record question` (Default collaboration mode: no `collaborationMode` was sent)
- Codex argv (private values redacted): `["codex","-c","features.hooks=false","app-server","--listen","stdio://"]`
- Thread parameters: `{"cwd":"<redacted>","sandbox":"read-only","approvalPolicy":"untrusted","approvalsReviewer":"user"}`
- First `turn/start` parameters (input omitted): `{"effort":null}`

Codex refused the tool (stderr: `request_user_input is unavailable in Default mode`) and posted the question as an `agentMessage` with `delivery: "async"` and `questions`, so this recording has no `item/tool/requestUserInput`. M1-47 made `plan` the scenario's collaboration mode, and the plan-mode recording is now `question`.

Prompt: `Use request_user_input to ask me whether to choose red or blue, then confirm my answer.`

Summary: `{"scenario":"question","description":"X2: server requestUserInput answer flow","checks":0,"events":26}`
