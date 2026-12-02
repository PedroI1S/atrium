# x3-hooks

X3 probe: PreToolUse hook invocation under features.hooks=true

Live recording made by `codex-record` against a real, logged-in Codex.

- Protocol: `atrium/0.167.2 (CachyOS Linux Rolling Release; x86_64) unknown (atrium; 0.0.0)` (`initialize` userAgent)
- Model: `gpt-6.1-sol` (`thread/start` response)
- Recorder: `codex-record --force --keep x3-hooks`
- Codex argv (private values redacted): `["codex","-c","features.hooks=true","app-server","--listen","stdio://"]`
- Thread parameters: `{"cwd":"<redacted>","sandbox":"read-only","approvalPolicy":"untrusted","approvalsReviewer":"user"}`
- First `turn/start` parameters (input omitted): `{"effort":null}`
- Run key (redacted): `{"permissions":"read-only","extra_args":[],"approval_policy":null,"collaboration_mode":null}`
- Run digest: `58ab663cb377cb49a6c897335eefcacc83fab52c48ffccc72e3cb86189162f29`

Prompt: `Run echo hook-probe using a shell command.`

Summary: `{"scenario":"x3-hooks","description":"X3 probe: PreToolUse hook invocation under features.hooks=true","checks":1,"events":30}`
