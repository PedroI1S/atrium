# x3-mcp-allow

X3 probe: the gate allows the MCP tool-call approval ({action: accept})

Live recording made by `codex-record` against a real, logged-in Codex.

- Protocol: `atrium/0.167.2 (CachyOS Linux Rolling Release; x86_64) unknown (atrium; 0.0.0)` (`initialize` userAgent)
- Model: `gpt-6.1-sol` (`thread/start` response)
- Recorder: `codex-record x3-mcp-allow`
- Codex argv (private values redacted): `["codex","-c","mcp_servers.probe.command=\"~/atrium-wt/M1-47-codex-live-fixes/target/debug/examples/codex-record\"","-c","mcp_servers.probe.args=[\"--mcp-probe-server\"]","-c","features.hooks=false","app-server","--listen","stdio://"]`
- Thread parameters: `{"cwd":"<redacted>","sandbox":"read-only","approvalPolicy":"untrusted","approvalsReviewer":"user"}`
- First `turn/start` parameters (input omitted): `{"effort":null}`
- Run key (redacted): `{"permissions":"read-only","extra_args":[],"approval_policy":null,"collaboration_mode":null}`
- Run digest: `58ab663cb377cb49a6c897335eefcacc83fab52c48ffccc72e3cb86189162f29`

Prompt: `Call the ping tool on the probe MCP server with input hello and report its output.`

Summary: `{"scenario":"x3-mcp-allow","description":"X3 probe: the gate allows the MCP tool-call approval ({action: accept})","checks":1,"events":33}`
