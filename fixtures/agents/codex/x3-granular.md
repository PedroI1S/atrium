# x3-granular

X3 probe: thread/start with a granular approvalPolicy object

Live recording made by `codex-record` against a real, logged-in Codex.

- Protocol: `atrium/0.167.2 (CachyOS Linux Rolling Release; x86_64) unknown (atrium; 0.0.0)` (`initialize` userAgent)
- Model: `gpt-6.1-sol` (`thread/start` response)
- Recorder: `codex-record x3-granular`
- Codex argv (private values redacted): `["codex","-c","features.hooks=false","app-server","--listen","stdio://"]`
- Thread parameters: `{"cwd":"<redacted>","sandbox":"read-only","approvalPolicy":{"granular":{"mcp_elicitations":true,"rules":true,"sandbox_approval":true,"request_permissions":true,"skill_approval":true}},"approvalsReviewer":"user"}`
- First `turn/start` parameters (input omitted): `{"effort":null}`
- Run key (redacted): `{"permissions":"read-only","extra_args":[],"approval_policy":{"granular":{"mcp_elicitations":true,"rules":true,"sandbox_approval":true,"request_permissions":true,"skill_approval":true}},"collaboration_mode":null}`
- Run digest: `e3507219b240d743997ff18c4dcff2ae6f3e1da434cdc2f7949688f3cef143d3`

Prompt: `Run python3 -c "print(9)" and report the output.`

Summary: `{"scenario":"x3-granular","description":"X3 probe: thread/start with a granular approvalPolicy object","checks":0,"events":29}`
