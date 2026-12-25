# issue112-refusal-banner: A refusal says what it is

Model: Claude Opus 5.6 · Reviewer: Gemini 4 Neon, read-only (Claude Sonnet when Gemini's quota is used up, D-P016)
Issue: #112 · Go: D-P016 (Pedro, 2026-12-24) · Branch: `agent/opus/issue112-refusal-banner`, from `dev` · Worktree: `../atrium-wt/issue112-refusal-banner`

## Goal
The banner says "another version of Atrium", with its restart buttons, only when the daemon speaks another protocol version. Read the issue in full (`gh issue view 112 --json title,body,comments`) and the rules for workers in `docs/agents/README.md`.

## Owned paths
- `app/src/ui/ConnectionBanner.tsx`, and a test file beside it
- `app/src/daemon/**`
- `app/src-tauri/tests/delivery_shapes.rs`
- `docs/agents/handoffs/issue112-refusal-banner.md`

## What must hold
1. **Another version** (`protocol_version` isn't the app's): the banner is as it is today, in words and buttons.
2. **The same version:** the banner says in plain words that the background service refused this app, shows the daemon's message, and has "Try again" (`reconnect`), like the `failed` state. It has no restart buttons: `replace` only replaces a daemon of another version (`Next::Stop` in `app/src-tauri/src/upgrade.rs`). A pop-out gets what it gets today in the `failed` state.
3. **The app's version in the frontend can't drift** from `atrium_protocol::PROTOCOL_VERSION`. `delivery_shapes.rs` already ties `app/src/daemon/delivery-shapes.json` to the Rust types: do the same for the version. Nothing decides by the text of `message`.
4. Every other state of the banner stays as it is, and so does every other reader of the `incompatible` state (search for them).

## Tests
In the frontend's own suite (`vitest`, `happy-dom` is there): both banners, with their texts and buttons, and a pop-out. In `delivery_shapes.rs`: the version. Each fails without its rule; say in the handoff which change shows it. Look at how the other tests in `app/src` render or avoid rendering components, and follow that.

## Not here
`app/src-tauri/src/**` (#110 has `upgrade.rs`), `crates/**`, the contracts, styles.

## Never
A real provider (`claude`, `codex`, `agy`), a real credential path, a signal to a process that the test didn't start, or code or test data in a shell heredoc or script: every change goes through the edit tools. No push, no merge, no other branch.
