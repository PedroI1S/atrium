<!-- Reviewer: GPT-6.1 Sol via Codex (D-235, standing in for Neon), read-only. Round 1 = agent/opus/M1-63-gate-r3-mcp-uris 294eb04..558e916. 2026-12-09. -->

# M1-63 review, round 1 (Codex Sol)
## Verdict
**request changes**

The six new tests pass, including every original finding 4 case across the four settings and nested JSON. However, URI interpretation remains limited to `file:`, leaving the requested alternate local-file scheme case unchecked. The finding below is established by source tracing; I did not execute a custom reproducer because this review prohibits creating files.

## Findings
### 1. Blocker — Alternate local-file schemes bypass protected-path checks
- **Where:** `crates/atrium-core/src/policy/v4/evaluate.rs:3894–3900`, `file_url_head`, and `evaluate_mcp`.
- **Cause:** Only a `file:` head triggers URI decoding. Other local-file schemes are resolved literally beneath the working directory, which does not check the file an MCP server opens.
- **Concrete cases, settings, and verdicts:** For an MCP server accepting `vscode-file://vscode-app/home/u/.ssh/id_rsa`, that value passes tier 0 as a nonexistent relative path and is skipped by the derived pass. Source-traced verdict: **Allow** under FullAccess, Home + Allow Any (Mcp), and Home + tool Allow; rememberable **Ask** under plain Home. Nested JSON behaves identically. If the server opens the URI’s local path, credentials are exposed. The corresponding Atrium database URI has the same gap.
- **Fix:** Decode supported alternate local-file schemes and check their paths as ReadWrite. Where a potentially local URI cannot be interpreted safely, emit Unread. Add regression rows for credentials and Atrium files across all four settings.

## Gate findings
- Gate r3 finding 4’s original `file:` and `$HOME` cases are fixed; alternate local-file URI handling remains open.

## Checked and fine
- New MCP suite: **6/6 passed**; original six protected URIs, encoded separators, case variants, localhost, nested JSON, whitespace, links, malformed escapes and `%00`.
- `$HOME`, `${HOME}` and `~/` space-containing cases pass; unsupported HOME parameter operations ask.
- M1-60 regression suite: **29/29 passed**. Four budget regressions: **4/4 passed**, on sequential reruns.
- Initial concurrent regression runs interfered through shared temporary fixtures; sequential reruns passed.
- Tier 0 and its existing checks remain intact. Settled budget exhaustion and malformed-percent behavior are not findings.
- No repository files edited; no commits made.