# M1-49-x3-hooks-trust: review round 1

Reviewer: Codex GPT-6.1 Sol `high`, read-only. Writer: the orchestrator (recorder change for X3's hook row).

## Verdict

**Request changes.** Open findings prevent approval under D-120. No files were modified.

The fixture is sanitized and records the hook completing **before the approval request**. Keeping gated classes `Unknown` is appropriate: this run establishes hook execution outside Atrium’s gate, without establishing enforcement over hook effects.

## Findings

1. **Medium — Appending trust tables can invalidate valid TOML.**  
   [codex-record.rs:826](/home/rodrigo/atrium-wt/M1-49-x3-hooks-trust/crates/atrium-agents/examples/codex-record.rs:826)  
   **Failing case:** the copied config contains `hooks = { state = {} }` or `[hooks]` followed by `state = {}`. Appending `[hooks.state."<key>"]` illegally extends an inline table, so the second app-server cannot parse its config. Confirmed with an in-memory TOML parse.  
   **Fix:** parse and merge trust entries into the isolated config, then serialize it, or use Codex’s config-write API.

2. **Medium — Trust setup failures leave copied credentials behind without `--keep`.**  
   [codex-record.rs:888](/home/rodrigo/atrium-wt/M1-49-x3-hooks-trust/crates/atrium-agents/examples/codex-record.rs:888)  
   **Failing case:** timeout, no hooks, malformed config, or a still-untrusted hook propagates through `prepare_probe_codex_home(...)?` after `auth.json` was copied. `run_scenario` returns before its success-only scratch cleanup.  
   **Fix:** establish a scratch-directory cleanup guard before preparation, covering error returns while honoring explicit `--keep`.

3. **Low — Documentation still contradicts the recorded evidence.**  
   [LIVE.md:140](/home/rodrigo/atrium-wt/M1-49-x3-hooks-trust/fixtures/agents/codex/LIVE.md:140) says fixtures contain no enforcement records, but `x3-hooks.jsonl:1` contains one with populated `config_sources`. Also, [normalizer.rs:58](/home/rodrigo/atrium-wt/M1-49-x3-hooks-trust/crates/atrium-agents/src/codex/normalizer.rs:58) still explains the hook caveat with “the probe’s hook never ran.”  
   **Failing case:** readers infer fallback descriptor evaluation or absent hook execution from documentation accompanying this fixture.  
   **Fix:** describe fallback behavior only for recordings lacking enforcement records, and explain `Unknown` using the observed hook execution before approval.

## Test gaps

- Existing test binaries passed: **codex_golden 7/7**, **consistency 12/12**. No fresh build or live recording was run.
- Raw and decoded fixture checks found no home path, username, or canary; TOML escaping round-tripped path keys containing backslashes and quotes.
- No automated coverage exercises the new helper’s timeout, RPC errors, source filtering, empty inventory, still-untrusted result, or cleanup paths.
- The normal RPC path kills and reaps its child; trust-file writes target the isolated `CODEX_HOME`, with no direct write to `~/.codex`.
