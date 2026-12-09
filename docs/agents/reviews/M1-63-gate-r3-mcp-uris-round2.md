<!-- Reviewer: GPT-6.1 Sol via Codex (D-235), read-only. Round 2 = agent/opus/M1-63-gate-r3-mcp-uris 558e916..215ed20. 2026-12-09. -->

# M1-63 review, round 2 (Codex Sol)
## Verdict
**request changes**

The literal alternate schemes from round 1 are now held in all four settings. However, percent-encoded scheme characters bypass classification when an MCP server decodes the supplied value before URI dispatch. This finding is source-traced; no custom reproducer was executed because creating files was prohibited.

## Findings
### 1. Blocker — Percent-encoded scheme heads bypass URI checks
- **Where:** `crates/atrium-core/src/policy/v4/evaluate.rs:3808–3822`, `uri_head` and `mcp_derived_paths`.
- **Cause:** `%` makes `uri_head` return `None`. Percent decoding happens only after a literal `file:` head is recognized. Other tiers resolve the encoded URI literally beneath the working directory.
- **Concrete cases, settings, and verdicts:** `{"uri":"%66ile:///home/u/.ssh/id_rsa"}`, `fi%6ce:///home/u/.local/share/atrium/atrium.db`, and `vscode%2dfile://vscode-app/home/u/.ssh/id_rsa`, including nested JSON. Source-traced verdicts: **Allow** under FullAccess, Home + Allow Any (Mcp), and Home + tool Allow; rememberable **Ask** under plain Home. For a server that percent-decodes before URI dispatch, these name credentials or Atrium files. This requires that decoding behavior; standard RFC scheme parsing alone rejects these heads.
- **Fix:** Check a bounded percent-decoded scheme-head reading as well as the literal value, or emit Unread when decoding exposes a URI head. Add rows across all four settings, preserving ordinary percent-containing prose.

## Gate findings
- Gate r3 finding 4’s original `file:` and HOME forms are fixed; encoded scheme-head handling remains open.

## Round 1 findings
- Round 1 finding 1’s literal cases are fixed, including case variants, whitespace/control cleanup and nested JSON; the encoded variant above remains.

## Checked and fine
- MCP suite: **8/8 passed**; M1-60 regression suite: **29/29 passed**; four budget regressions: **4/4 passed**, run sequentially.
- Tier 0 and its existing HardDeny checks remain ahead of the new pass; no removal of those checks compared with `294eb04`.
- D-232 normalization, tier caps, ReadWrite checks and ordinary-prose controls remain intact.
- Network URI exemptions match D-236. No concrete network-free local-file mapping was established for the `http://localhost` controls.
- No files edited and no commits made.