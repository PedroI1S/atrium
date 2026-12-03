# M1-54 review, round 3 (Sonnet)

Reviewer: Claude Sonnet 5.5, read-only: the round 2 rework `dfffe075..HEAD` (`b248d84e`, `0e5fecf8`, `0449884c`) and the whole diff from `54a47d1d` once more. Verification on a merge with `dev` passed first: 1217 tests (both new tests green), clippy, protocol, app checks.

**Verdict: request changes** (1 nit). Both round 2 findings are fixed; nothing new came in.

## Findings
1. **[nit] `codex/adapter.rs` `RESERVED_ENV_NAMES` (~line 319): reserve `NODE_COMPILE_CACHE`** (the writer's open call). It names a folder from which Node loads previously compiled module code for the npm launcher, the same class as the reserved `NODE_PATH`; how Node validates the cache against the source isn't confirmed, so refuse. No ordinary MCP credential uses it, and the message offers a way out. **Fix:** add it to the list, to `node_env_is_accepted_but_node_variables_that_load_code_are_refused`, to the doc comment's "load code" bullet and the handoff list.

## Checked and fine
- **Round 2 finding 1:**
  - `NODE_` prefix removed; exact names `NODE_OPTIONS`, `NODE_PATH`, `NODE_REPL_EXTERNAL_MODULE`, `NODE_EXTRA_CA_CERTS`, `NODE_TLS_REJECT_UNAUTHORIZED`, `NODE_USE_SYSTEM_CA`, `OPENSSL_CONF`, `NODE_USE_ENV_PROXY`, case-insensitive.
  - `NODE_ENV=production` is accepted and passed through; each reserved name (and `node_options`) is refused before spawn, with no value in the message; the docs and handoff match.
  - `OPENSSL_CONF` and `NODE_USE_ENV_PROXY` are rightly reserved (OpenSSL config and providers; honouring the reserved proxy variables).
- **Round 2 finding 2:** the message offers another variable name (`MY_SERVER_API_KEY`), names the server and variable, no value; tested with `OPENAI_API_KEY`.
- **Earlier rounds:** round 1 fixes stand; M2, M3, m2, m3, m9 unchanged; `codex-fake.rs` the one accepted edit outside the paths; no recorded `.jsonl` changed; finding 6 in `m1-must-fix.md` X3.
