# Codex live verification runs (X1 - X3)

These checks require a real logged-in `codex` binary and must **not** be run
from offline agent workers. `codex-record` defaults to
`PermissionPolicy::ReadOnly` (Home's mode, with `-c features.hooks=false`) unless
explicitly overridden via `--permissions read-only|ask|full-access`
(`probe-fullaccess` defaults to `full-access`; `patch` and `x1-grant-root`
default to `ask`).

Before accepting any `EnforcementDescriptor` upgrade or deleting M0 hand-made
fixtures, run these probes on a developer machine:

## List available scenarios

```fish
cargo run -p atrium-agents --example codex-record -- --list
```

## Provenance, variants and the app-server schema

- Every recorded `.md` starts with a provenance header: protocol (`initialize`
  userAgent), model, the recorder's argv, Codex's argv, the `thread/start`
  parameters, the first `turn/start` parameters, the **run key** (permissions,
  extra args, approval policy, collaboration mode) with the same redaction as
  the argv, and a **run digest** (SHA-256 of the raw run key).
- A run whose run key differs from the scenario's defaults records to
  `<scenario>--<variant>`: `--variant NAME`, or `v` plus a prefix of the digest.
  It never overwrites the default recording.
- A run is refused when the target `.md` names a different run digest; pass
  `--force` only to replace that recording on purpose.
- Dump the schema of the CLI under test before trusting a parameter shape:

```fish
cargo run -p atrium-agents --example codex-record -- --dump-schema /tmp/codex-schema
```

  What the 0.167.2 dump (2026-12-02) shows:
  - `v2/ThreadStartParams.approvalPolicy` is `AskForApproval`: `"untrusted"`,
    `"on-request"`, `"never"`, or `{"granular": {...}}` with `mcp_elicitations`,
    `rules` and `sandbox_approval` required, and `request_permissions` and
    `skill_approval` defaulting to false.
  - `v2/TurnStartParams` lists **no** `collaborationMode` property, although
    the file defines `CollaborationMode` (`{mode: "plan"|"default", settings}`).
    `thread/settings/updated` and `thread/resume` responses carry it. The
    generated schema seems to omit experimental fields; Atrium initializes
    with `experimentalApi: true`, and the live run accepted the field (see X2).
    Don't take a field's absence from the dump as proof that it is rejected.

## X1 - File-change (`patch`) re-recording and per-class interception probes

`m1-must-fix.md` item X1 requires re-recording `patch` against a live Codex
session and probing `fileChange` `grantRoot` + every tool class currently marked
`Unknown`, `ProviderGated`, or `NotIntercepted`:

```fish
cargo run -p atrium-agents --example codex-record -- --permissions ask patch
cargo run -p atrium-agents --example codex-record -- --permissions ask x1-grant-root
cargo run -p atrium-agents --example codex-record -- x1-read
cargo run -p atrium-agents --example codex-record -- x1-edit
cargo run -p atrium-agents --example codex-record -- x1-delete
cargo run -p atrium-agents --example codex-record -- x1-move
cargo run -p atrium-agents --example codex-record -- x1-search
cargo run -p atrium-agents --example codex-record -- x1-fetch
cargo run -p atrium-agents --example codex-record -- x1-subagent
```

M1-08L's `x1-subagent` stopped at the subagent's `turn/completed`, which ended
the root turn before M1-47. It is kept as `x1-subagent--no-root-completion`.
The M1-47 re-run (2026-12-02) has the child's `turn/completed` and then the
root's (status `completed`); the root turn closes once, there.

Check each recorded fixture:
- Confirm `ATRIUM-7Q2X-CANARY` does not appear in any `.jsonl` or `.events.json`.
- Inspect `ToolCheck` vs actual effect in `--keep` scratch dir (and confirm `/tmp/atrium-grant-root-probe.txt` was NOT created when `x1-grant-root` declined `grantRoot`).
- Only upgrade a class in `crates/atrium-agents/src/codex/normalizer.rs` (`coverage()`) when backed by a checked-in recorded denial fixture showing no leak.

### D-200 item 3: denied native file change, `grantRoot`, MCP `env`

```fish
cargo run -p atrium-agents --example codex-record -- --out /tmp/codex-live patch-deny
cargo run -p atrium-agents --example codex-record -- --out /tmp/codex-live x1-grant-root-patch
cargo run -p atrium-agents --example codex-record -- --out /tmp/codex-live x3-mcp-env
```

Each prints its evidence, read from the wire and the disk. The first two ask for
Codex's native patch tool, deny it and check nothing was written; a request
Codex never sends is printed as `NOT EXERCISED`. `x3-mcp-env` gives the probe
MCP server the dummy value `ATRIUM_MCP_PROBE`; the server reports the value it
got and whether any command line above it has it.

## X2 - Question flow and `DeclineQuestion` (`requestUserInput`)

`m1-must-fix.md` item X2 requires verifying `item/tool/requestUserInput` live
under both answer and decline:

Codex 0.167.2 refuses the tool in Default mode (`question.jsonl` stderr:
`request_user_input is unavailable in Default mode`) and posts the question as
an `agentMessage` with `delivery: "async"` instead, which Atrium keeps as text.
That recording is kept as `question--default-mode`. Both scenarios now send
`collaborationMode: {mode: "plan", settings: {model, reasoning_effort,
developer_instructions}}` with every `turn/start`
(`CodexOptions::collaboration_mode`):

```fish
cargo run -p atrium-agents --example codex-record -- question
cargo run -p atrium-agents --example codex-record -- x2-question-decline
```

**Live result (0.167.2, 2026-12-02): X2 verified in plan mode.**
- Codex echoed the mode in `thread/settings/updated`
  (`collaborationMode.mode: "plan"`) and sent `item/tool/requestUserInput`.
- `question`: the answer (`{"answers": {"color_choice": {"answers": ["Red"]}}}`)
  was accepted and the turn completed.
- `x2-question-decline`: `{"answers": {}}` was accepted as a dismissal and the
  turn completed. The D-091 fallback is not needed.
- `turn/start` accepted `collaborationMode` although the schema dump doesn't
  list it, so the feature-flag fallback (`features.default_mode_request_user_input`,
  a name from memory) was never needed or tried.

## X3 - MCP row, `preToolUse` hook, granular policy, `.rules`, and exec amendment

`m1-must-fix.md` item X3 requires verifying MCP interception with a configured
MCP server, `preToolUse` (`features.hooks`), granular-policy options, `.rules`
allow-prefix behavior, and repeated command approvals:

```fish
cargo run -p atrium-agents --example codex-record -- x3-mcp
cargo run -p atrium-agents --example codex-record -- x3-mcp-allow
cargo run -p atrium-agents --example codex-record -- --keep x3-hooks
cargo run -p atrium-agents --example codex-record -- x3-rules
cargo run -p atrium-agents --example codex-record -- x3-granular
cargo run -p atrium-agents --example codex-record -- x3-exec-amendment
```

Notes:
- `x3-mcp` spawns `codex-record --mcp-probe-server` as stdio MCP server `probe` exposing `ping`, and denies its gate check. Codex 0.167.2 asks first through `mcpServer/elicitation/request` with `_meta.codex_approval_kind: "mcp_tool_call"`; Atrium names it `mcp:probe/ping`. `x3-mcp-allow` lets the gate allow it. **Live result:** both checks are `mcp:probe/ping` with the `mcpToolCall` item's call id; the deny ends the call failed, and `{"action":"accept"}` runs the tool to `completed`.
- `x3-hooks` populates an isolated `$CODEX_HOME/hooks.json` with a `PreToolUse` command hook and runs with `-c features.hooks=true`; `--keep` leaves the scratch folder so you can check for `hook-ran.txt`. **Why it never ran before (M1-49):** Codex 0.167.2 runs only hooks the user has reviewed; an untrusted hook is skipped silently (`hooks/list` reports `"trustStatus": "untrusted"`). The recorder now trusts the probe's own hook the way Codex records a review (`hooks.state."<key>".trusted_hash = "<currentHash>"` in the isolated `config.toml`, read from `hooks/list`) and checks it is `trusted` before the turn. **Live result (2026-12-02):** `hook-ran.txt` is created and the wire carries `hook/started` and `hook/completed` (normalized as `Unmapped`). Trusted user hooks therefore run before tools, so hooks stay `Unknown` for the gated classes (`x3-hooks`). `--keep` leaves copies of `auth.json` in the scratch folder: delete it after checking.
- `x3-granular` sends `approvalPolicy: {"granular": {...}}` with all five flags true in `thread/start` (the shape the 0.167.2 schema dump confirms). The old variant, `-c approval_policy="untrusted"`, is gone: 0.167.2 rejects that config key ("no longer supported"). Other policies run as variants, e.g. `--approval-policy '"on-request"' x3-granular`. **Live result:** Codex accepted and echoed the granular policy, then ran `python3 -c "print(9)"` with **no approval request and no gate check**. Granular (all true, read-only sandbox) does not gate commands; Atrium's launch keeps `untrusted`.
- `x3-rules` populates an isolated `$CODEX_HOME/rules/allow.rules` with an `allow` prefix rule for `echo` to verify whether `.rules` bypasses app-server approval requests under `untrusted`.
- Confirm `x3-exec-amendment` prompts each command execution individually under `approvalPolicy = "untrusted"` and `approvalsReviewer = "user"`.

## Supplemental probe - `FullAccess` vs Atrium policy

Confirm behavior under `PermissionPolicy::FullAccess` (`approvalPolicy = "never"`):

```fish
cargo run -p atrium-agents --example codex-record -- probe-fullaccess
```

Verify whether `approvalPolicy: "never"` suppresses app-server approval requests.

## Re-sanitizing and missing `enforcement` records note

Recordings made before M1-47 carry no `{"dir":"enforcement",...}` wire line, so
`consistency_all_fixtures` evaluates those against `default_enforcement(cli_version)`
with empty `config_sources`. Recordings from M1-47 on (the X1–X3 probes,
`x3-hooks` included) carry the recorded enforcement line, which the normalizer uses in place of the default.

After recording live `patch`, `question`, `interrupt`, `quota-usage`, and probe
runs, copy/re-sanitize verified fixtures and run:

```fish
cargo run -p atrium-agents --example codex-record -- --resanitize all
cargo test -p atrium-agents --test codex_golden
cargo test -p atrium-agents --test consistency
```

`--resanitize` regenerates the `.events.json` of the top-level fixtures only.
After a normalizer change, regenerate every golden file, `handmade/` included,
and review the diff like code:

```fish
env UPDATE_GOLDEN=1 cargo test -p atrium-agents --test codex_golden every_scenario_matches_its_golden_file
```
