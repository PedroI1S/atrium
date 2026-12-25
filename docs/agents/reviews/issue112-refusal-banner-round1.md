# issue112-refusal-banner review, round 1 (Neon)

## Verdict
**approve**

## Findings
None.

## Already on dev
None.

## Checked and fine
- **Every daemon refusal and live transitions:** Checked all three `refuse(...)` sites in [server.rs](../../../crates/atrium-daemon/src/server.rs#L140-L256) through [connection.rs](../../../crates/atrium-client/src/connection.rs#L427-L449) and [upgrade.rs](../../../app/src-tauri/src/upgrade.rs#L281-L286). Same-version `"too many clients"` stays in `connecting`; another `protocol_version` renders `<Upgrade>` (restart buttons in main, none in pop-out); same-version refusal (e.g. `"unverified client"`) renders "The background service refused this app", `"Its answer: {s.message}"`, and "Try again" in both main and pop-out, matching `failed`. Because the branch in [ConnectionBanner.tsx](../../../app/src/ui/ConnectionBanner.tsx#L50-L71) re-evaluates inside Solid's reactive child expression on every `daemon().connection` update, switching directly from one refusal to another disposes any `<Upgrade>` instance (clearing its local `asked` pending state) and mounts the new banner cleanly.
- **"Try again" path:** `reconnect` in [client.ts](../../../app/src/daemon/client.ts#L146-L148) invokes `bridge_reconnect` in [lib.rs](../../../app/src-tauri/src/lib.rs#L586-L588) (unrestricted by window label, so it works from pop-outs too), which sends `Control::Reconnect(None)` and wakes the connection loop parked on `Ended::Refused` in [connection.rs](../../../crates/atrium-client/src/connection.rs#L312-L321) to reset backoff and retry `connect`.
- **Other readers of `incompatible`:** Grepped `app/` and `scripts/`. [shell.css](../../../app/src/styles/shell.css#L32) styles both refusal kinds identically by `data-kind="incompatible"`; [roundtrip.ts](../../../app/src/roundtrip.ts#L183-L188) waits on `connection.type === "incompatible"` against [screenshots.py](../../../app/scripts/screenshots.py#L82) (`protocol_version: 0`), so the screenshot run still captures the restart banner. No other frontend reader assumes `incompatible` means another version.
- **Version sync and JSON loading:** [delivery_shapes.rs](../../../app/src-tauri/tests/delivery_shapes.rs#L44-L47) checks the whole [protocol-version.json](../../../app/src/daemon/protocol-version.json) via `include_str!` against `atrium_protocol::PROTOCOL_VERSION` (`3`); [types.ts](../../../app/src/daemon/types.ts#L7-L10) re-exports it from that JSON file, and [connection-banner.test.ts](../../../app/src/ui/connection-banner.test.ts#L25-L31) reads the JSON file independently. [tsconfig.json](../../../app/tsconfig.json) (`resolveJsonModule: true`, `moduleResolution: "bundler"`) and [vite.config.ts](../../../app/vite.config.ts) handle default JSON imports cleanly for `tsc`, Vitest, Vite dev, and `vite build`.
- **Tests, docs, and owned paths:** Every test in [connection-banner.test.ts](../../../app/src/ui/connection-banner.test.ts) and [delivery_shapes.rs](../../../app/src-tauri/tests/delivery_shapes.rs) matches its name and the failure mutations listed in [issue112-refusal-banner.md](../../../docs/agents/handoffs/issue112-refusal-banner.md), is deterministic (no sleeps, timers, temp files, or spawned processes) on Linux and macOS, and cleans up DOM and signals in `afterEach`. Comments and handoff claims match the code, and worker commits touch only the brief's owned paths.
