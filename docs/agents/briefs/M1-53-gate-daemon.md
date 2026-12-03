# M1-53-gate-daemon: the daemon findings of the M1 gate

Model: Claude Opus 5.5, as a Claude Code subagent on Pedro's plan · Reviewer: Claude Sonnet 5.5, read-only (D-200; the same provider as the writer, by the driver's choice)
Go: D-200 · Dispatch: needs Pedro's go · Branch: `agent/opus/M1-53-gate-daemon`, from `dev` · Worktree: `../atrium-wt/M1-53-gate-daemon`

## Background
The M1 gate's two reviews are `docs/agents/reviews/M1-gate-argon.md` (security, Neon) and `M1-gate-astra.md` (architecture, Opus); the merged list is `M1-gate-findings.md`. This task fixes M1, m4, m5, m7 and m8 from that list, and one comment from M4 (D-200 item 2). Read each finding in its review first; the line references are on `c65f6d9a`, whose code equals `dev`'s.

## Goal
### M1: protect Atrium's login service files and the app (security; Neon 4, Opus 1.1)
- Today `Daemon::start` (`crates/atrium-daemon/src/lib.rs`, around line 698) protects only the runtime folder, the data folder and `current_exe()` (the daemon). D-050 and contract `m1.md` §9 promise that Atrium's config, **service units and app binary** can't be written, and the `atrium-self` text in `atrium-protocol/src/policy.rs` says the same.
- Add to `protected_paths`, resolved with the same `resolved()` helper:
  - the login service files `atrium_host::lifecycle` installs: `~/Library/LaunchAgents/dev.atrium.daemon.plist` on macOS; on Linux the systemd user unit `atriumd.service` under `$XDG_CONFIG_HOME/systemd/user/` (default `~/.config/systemd/user/`) **and** the `default.target.wants/atriumd.service` link. Expose these paths from `lifecycle.rs` (one function the install code also uses), so the two can't drift;
  - the app: when the daemon's executable is inside a macOS bundle (`…/X.app/Contents/MacOS/atriumd`), the whole `X.app`; otherwise the app executable beside the daemon (the `atrium` that `app/src-tauri/src/bridge.rs` `daemon_executable()` pairs with).
- Protect the paths whether or not the files exist yet (an agent creating the plist must be blocked too).
- **Tests** (daemon level, through the session gate, under FullAccess and Home): `Write` and `Edit` of the plist path and of the unit path are **HardDeny atrium-self**; the shell forms `cp x <plist>`, `mv x <plist>`, `ln -sf x <plist>`, `tee <unit>`, `rm <unit>` likewise; and a write to an unrelated file in `~/Library/LaunchAgents/` stays as it is today. Use a temp home; never touch the real `~/Library` or `~/.config`.

### m4: `Ledger::answer` accepts an approval's request id (Neon 10)
- `crates/atrium-core/src/policy/ledger.rs`: `answer` must refuse a row that is an approval, the same way `resolve` and the daemon's `DeclineQuestion` already tell the two kinds apart. Return the existing "unknown request" error. Test: answering an open approval's id leaves it pending and errors.

### m5: connection slots before `Hello` (Neon 11)
- `crates/atrium-daemon/src/server.rs`: an unverified connection holds one of the 32 slots for up to 5 s, and when the slots are full every new connection spawns a refusal task with no bound.
- Identify the peer (`peer::identify`) before a connection takes a slot, and bound the refusal tasks (a small semaphore; past it, close at once). Keep the existing limits and messages otherwise.
- Test: with all slots held by unverified sockets, the app's connection still gets through once a slot frees, and opening many sockets doesn't grow the number of refusal tasks past the bound.

### m7: `unsafe` outside `atrium-host` (Opus 2.2; contract §2, D-061)
- `crates/atrium-daemon/src/main.rs` `extend_provider_path` calls `std::env::set_var("PATH", …)` in an `unsafe` block. Move the `set_var` call into a small `atrium-host` function (the only crate that may hold `unsafe`), documented as "call before any thread starts", and call it from `main`. The PATH computation stays in the daemon.
- `app/src-tauri/src/upgrade.rs`'s tests use `unsafe` for `signal(2)` and `pre_exec`. Move that helper into `atrium-host` behind a `test-support` cargo feature, used only as a dev-dependency feature by `app/src-tauri`. Keep the tests' behaviour as it is.
- After this, `grep -rn "unsafe" crates app/src-tauri/src` outside `atrium-host` and `app/src-tauri/src/macos.rs` finds nothing.

### m8: synthetic threads are listed and exported as Claude (Opus 2.3)
- `crates/atrium-daemon/src/fake.rs` stores synthetic threads under `Provider::Claude`, so exports say "Claude Code".
- **Don't change the wire** (`Provider` is in `atrium-protocol`). Synthetic sessions already have native ids starting with `atrium-fake:`. Use that: the export names the agent "Synthetic agent (test)" for such a thread (`crates/atrium-core/src/history/export.rs`), and wherever the app shows the provider for a thread and can see the native id, it says the same. If the app can't see the native id without a wire change, leave the app as it is and say so in the handoff.
- Tests: a synthetic thread's Markdown and JSONL exports name the synthetic agent; a Claude thread's still say "Claude Code".

### M4's comment (D-200 item 2: release identity deferred to M8)
- `app/src-tauri/src/bridge.rs` (above `write_dev_identity`) says "A release daemon has the identity compiled in and ignores the file". That isn't true yet. Say instead that release builds know no app identity until M8 packaging (D-200), so a release daemon refuses the app. Make the comment in `crates/atrium-daemon/src/main.rs` agree.

## Owned paths
- `crates/atrium-daemon/**` and its tests.
- `crates/atrium-host/src/lifecycle.rs`, a new `crates/atrium-host/src/` module for the PATH and test-support helpers, `crates/atrium-host/src/lib.rs` (to export them), `crates/atrium-host/Cargo.toml` (the feature).
- `crates/atrium-core/src/policy/ledger.rs` and `crates/atrium-core/src/history/export.rs`, with their tests.
- `app/src-tauri/src/bridge.rs` (the comment only), `app/src-tauri/src/upgrade.rs` (its tests), `app/src-tauri/Cargo.toml` (the dev-dependency feature), and the app file that shows a thread's provider, if m8 reaches it.
- The handoff `docs/agents/handoffs/M1-53-gate-daemon.md`.
- **Not yours:** the rest of `atrium-core/src/policy/` (M1-52), `atrium-agents` (M1-54), `app/src/ui/Security.tsx` and `app/scripts/` (M1-55), `atrium-protocol`, the contracts. A needed change there is a change request in the handoff.

## Rules
- Follow `docs/agents/README.md`. Under D-123 run only `cargo fmt --all` and `cargo check --workspace --tests`. The orchestrator verifies.
- Never put test data in shell heredocs. Tests use temp folders and a fake `HOME`; never read or write the real `~/Library`, `~/.config` or credential paths.
- Both macOS and Linux must build; gate platform-only tests with `cfg`.
- Commit after each item; if you stop early, commit and write a partial handoff.

## Handoff
For each item: the cause, the fix, the commits and the tests. List the exact test names for the orchestrator to run.

## Definition of Done (the orchestrator's verification)
- [ ] fmt, workspace clippy `-D warnings`, `scripts/check-protocol-ts`, `cargo test --workspace --no-fail-fast`, and the app's typecheck, vitest and build clean.
- [ ] The M1 demo (`app/scripts/m1_demo.py`) still passes 27/27.
- [ ] Sonnet's review: approve with no findings (D-120).
