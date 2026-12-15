# Decisions

**History, D-001 to D-256.** New decisions are files in [`decisions/`](decisions/) (`WORKFLOW.md`, D-P001).

## D-001 — 2026-10-22 — Orchestration runs from Claude Code
Opus 5.5 in Claude Code orchestrates. Workers run headless: Claude subagents (Sonnet/Opus), `codex exec` (Sol/Astra), `agy -p` (Argon/Flash). MonoCode is used for viewing and as a fallback. See PLAN §8.7.

## D-002 — 2026-10-22 — agy workers are governed by a PreToolUse policy hook
Headless `agy` 1.4.5 auto-denies every command that would need a prompt, and hook `allow` can't grant permissions, but hook `deny` is enforced even under `--dangerously-skip-permissions`. So `agy` workers run with skip-permissions, and `scripts/agy-policy.py` (matcher `"*"`, fail-closed allowlist; originally `.agents/hooks/agy_policy.py`, moved by D-006) is the policy. It's a guardrail, not a security boundary: build scripts can still run arbitrary code. Re-test with every `agy` upgrade. **Approved by Pedro, 2026-10-22.**

## D-003 — 2026-10-22 — Orchestration logs live in `.orchestration/`
`.agents/` is `agy`'s project customization root (hooks, skills, plugins), so orchestration state lives in the git-ignored `.orchestration/` instead.

## D-004 — 2026-10-22 — Codex workers get network access in their sandbox
`codex exec -s workspace-write` blocks network by default, which breaks crate and npm downloads. Workers run with `-c sandbox_workspace_write.network_access=true`; writes stay confined to the worktree.

## D-005 — 2026-10-22 — Push policy
Remote: `github.com/PedroI1S/atrium` (private). Plan and doc changes (`PLAN.md`, `docs/`) are pushed right away. Code is pushed only at milestone gates, after Pedro's sign-off. Workers never push. **Decided by Pedro.**
**Amended 2026-10-23 (Pedro):** orchestration tooling (`scripts/`, `docs/agents/`, `.gitignore`, agent config) counts as docs and is pushed right away. The milestone-gate rule applies to Atrium's own code (`crates/`, `app/`, `images/`, …).

## D-006 — 2026-10-23 — The agy worker policy applies only to worker worktrees
**Problem:** the hook was committed in the repo's `.agents/`, so `agy` applied it to Pedro's own sessions in this project. It also found its script via `$(git rev-parse --show-toplevel)`, which fails whenever `agy` runs a hook outside the repo. The result was "External hook 'atrium-worker-policy' failed to execute" and blocked tool calls, e.g. reading `PLAN.md`.
**Fix:**
- The policy moved to `scripts/agy-policy.py` and is no longer committed as a hook.
- `scripts/agent-run` writes `.agents/hooks.json` (git-ignored) into each worker worktree at launch, with absolute paths to `python3` and the policy, so it doesn't depend on the working directory.
- The policy now denies any worker write to `.agents/`, so workers can't edit their own hook. The policy file itself lives in the main checkout, outside the worker's worktree.

## D-007 — 2026-10-24 — Two drivers, `dev` branch, handoff checkpoints
Pedro builds Atrium with a partner, in turns, never at the same time. **Requested by Pedro.**
- All work happens on `dev`. Docs and tooling are pushed right away; merged code is pushed at every handoff. `main` moves only at milestone gates. This amends D-005, where merged code would otherwise stay on one machine.
- `docs/agents/DRIVER.md` is the baton, managed by `scripts/handoff start|end|status`. `handoff/<date>-<driver>` tags are the checkpoints.
- Rules are shared through `CLAUDE.md` / `AGENTS.md`, not machine-local memory. `scripts/doctor` checks a machine.
- Either driver can approve contracts, phase gos and gates; security/approval default changes need both.

## D-008 — 2026-10-24 — Go for the M0 contract phase
**Pedro gave the go** for the M0 contract phase only: contracts and briefs, no dispatch. Drafted by the orchestrator:
- `crates/atrium-protocol` (normalized agent events, daemon wire protocol), `crates/atrium-agents` (adapter interface, fixtures);
- `docs/contracts/m0.md` (layout, ownership, fixture scenarios, UI token architecture);
- briefs `M0-01` … `M0-09`.

Live provider runs that workers' sandboxes or policy can't do (Codex app-server inside Codex, `agy`/`opencode` under the `agy` worker policy) are recorded by the orchestrator during verification. The worker policy is **not** widened, since that would change a security default and need both drivers. **Contract approval and dispatch: pending.**

## D-009 — 2026-10-24 — M0 contracts revision 2 (Astra review applied)
GPT-6 Astra reviewed revision 1 read-only (`docs/agents/reviews/M0-contracts.md`): 2 blockers, 12 majors, 1 minor, all accepted. **Pedro asked for all 15 fixes to be applied.** Main changes:
- **Policy enforcement**: a `ToolGate` in `SessionConfig` sees every interceptable tool call before it runs, fails closed, and adapters report `Interception::AllToolCalls | ProviderGated`. Each adapter report has an enforcement matrix. `FullAccess` is rejected on local transport.
- Events: `RequestResolved`, structured question answers, replacement fields on `ToolCallUpdated`, `QuotaUpdated` vs `RateLimited`, per-turn `Usage` semantics, and two lifecycles (established vs pre-session failure) with a fixed closing order.
- Adapters: `AdapterInput` + `Normalizer::on_input` (live and replay share one state machine), bounded buffers, deadlines, a saturation test.
- Wire: socket security, `Subscribe` with a response, "last applied" cursors, no automatic command retries; `AgentLaunch::Native` is an M0 placeholder.
- Fixtures: structured `Sanitizer`; new scenarios `gate-deny`, `question`, `interrupt`, `startup-error`.
- `agy`: the hook bridge fails closed, retry grants are bound to exact arguments and used once, and live hook-failure tests are run by the orchestrator.

**Still open for the drivers:** hard-deny scope for `ProviderGated` providers (a security default, needs both); the Linux measurement owner/deadline; the push-policy question for local contract code. **Contract approval: pending.**

## D-010 — 2026-10-24 — Linux measurements are owned by Pedro's partner
**Decided by Pedro.** The Linux/WebKitGTK measurements that PLAN §5 asks for in M0 (screencast, streaming, UI shell: blur fallback, 120 Hz smoothness, idle memory) are run by the partner on their machine. Each UI spike report lists exactly what that run must check.

## D-011 — 2026-10-24 — The user decides; Atrium sets safe defaults but doesn't forbid choices
**Decided by Pedro.** Atrium ships safe defaults, but it doesn't take choices away from the user. In particular, `PermissionPolicy::FullAccess` is available on the host, not only in a sandbox. This reverses that part of revision 2 (Astra finding 1, which made `FullAccess` + local transport `Unsupported`). The gate is still called wherever an adapter can intercept, and applies whatever rules the user has set. Defaults are unchanged (`Ask` for workspace threads, `ReadOnly` for Home). Added to PLAN §0 as design principle 7.

## D-012 — 2026-10-24 — Provider enforcement levels are shown to the user, never used to restrict
**Decided and approved by Pedro (owner), 2026-10-24.** (Originally recorded as also needing the partner; D-013 removed that requirement.)
- Each provider gets an enforcement level from the M0 enforcement matrix: *Full* (every tool call passes the gate) or *Partial* (only what the provider asks about).
- The level is shown in the provider picker, the thread header and *Settings → Agents*, with an explanation and the matrix.
- Atrium never blocks, downgrades or forces a sandbox on a provider because of its level.
- Rules and the hard-deny list still apply to every call the gate sees.
- PLAN §3.12 updated, which also adds the *Full access* preset from D-011.

## D-013 — 2026-10-24 — Pedro is the project owner; security defaults need only his approval
**Decided by Pedro.** This amends D-007: there is no partner sign-off for security or approval defaults (policy hook, sandbox, approval presets, editor AI trust levels). Pedro decides them as the owner; the partner can propose. Either driver can still approve contracts, give phase gos and sign off gates. It closes the D-009 open item on hard-deny scope through D-012, approved by Pedro. PLAN §8.9 and `docs/agents/HANDOFF.md` updated.

## D-014 — 2026-10-24 — M0 contracts revision 2 approved and frozen
**Approved by Pedro.** Frozen: `crates/atrium-protocol`, `crates/atrium-agents`, `docs/contracts/m0.md`, and briefs M0-01 … M0-09, all as of revision 2 (D-009, with D-011 applied). The code is tagged `contracts/m0-r2`, local until the next handoff (D-007). From now on, any change goes through `docs/agents/change-requests.md`. **Dispatch: not yet. Pedro will give a separate go.** Before M0-03/M0-04 are dispatched, the `agy` 1.4.7 hook check (HANDOFF.md) must pass.

## D-015 — 2026-10-25 — Argon paused (weekly limit used up; no paid overage)
**Decided by Pedro.** Gemini 4 Argon isn't used until Pedro says otherwise. Reassignments, following PLAN §8.3 (escalate across providers):
- **M0-03 (`agy` adapter) and M0-04 (ACP adapter)**: Argon's work stays on its branches. Any further fix rounds go to **Sonnet 5.5**, and their reviewer becomes **GPT-6.1 Sol** (never the author's provider).
- **Reviews Argon would have done** (cross-provider for Anthropic-authored work, security and isolation reviews): **Sol**, and **GPT-6 Astra** for gate/security reviews (with Pedro's OK for each Astra launch, as before).
- Gemini 3.8 Flash isn't affected by this decision (M0-09 stays with Flash).

Both providers have limits too (Codex on ChatGPT Plus ran out on 2026-10-25), so dispatch respects them. When a worker hits a limit, it's paused and resumed after the reset, not re-routed silently.

## D-016 — 2026-10-25 — `agy` fails open on a broken hook config; `agent-run` now validates it
A live run of the M0-03 hook-failure harness on `agy` 1.4.7 (with a control case that proved tools do run) showed:
- a broken hook **helper** fails closed: missing binary, non-zero exit, invalid JSON output, timeout;
- a broken hook **config** fails **open**: when `hooks.json` is unreadable or malformed, `agy` ignores it, and under `--dangerously-skip-permissions` it runs every tool.

This amends D-002's assumption. `scripts/agent-run` now parses the generated `hooks.json` and self-tests the policy before launching an `agy` worker, and refuses otherwise. The M0-03 adapter gets the same check (fix round 2). It's hardening, not a change to any default.

## D-017 — 2026-10-25 — Claude keeps its native settings; external hooks make enforcement Partial
**Decided by Pedro (owner).** The Claude adapter loads the user's native Claude Code settings by default (user, project, local, managed), as PLAN §3.2 and D-011 require. When those settings define hooks that run outside Atrium's gate, the adapter reports its enforcement level as *Partial*, with the reason (D-012), instead of disabling the user's configuration. A `setting_sources` option lets a user restrict it. Fixtures are recorded with external settings off so they stay machine-independent. This closes the open item from the M0-01 review (finding 1).

## D-018 — 2026-10-25 — M0-03 and M0-04 merged as spikes; review findings become M1 must-fixes
**Decided by Pedro.** Both reviews (Sol) said rework, each with a security blocker: the M0-03 hook-config race, and M0-04 inherited agent rules re-enabling Code Mode. Both tasks had used their two fix rounds. They're merged as spikes, since their M0 questions are answered (real protocols, gating feasibility, fail-open behaviour). Every finding is recorded in `docs/agents/m1-must-fix.md`, which becomes part of the Definition of Done of the M1 tasks that turn these spikes into real adapters.

## D-019 — 2026-10-25 — OpenCode keeps native Code Mode; enforcement shown as Partial
**Decided by Pedro (owner).** As with Claude (D-017): Atrium sessions keep OpenCode's native Code Mode (`execute`) on by default. It can't be gated, so the provider's enforcement level is shown as *Partial*, with the reason (D-012). The user's own MCP servers keep working through it. Turning Code Mode off per session (Full enforcement, but then the user's own MCP servers need direct mode) is offered as an option. The M0-04 spike denies it by default; M1 flips the default (`m1-must-fix.md` O1).
*Gate note (2026-10-26, `reviews/M0-gate.md`):* "Full" with Code Mode off is only claimed once O1 holds for every agent (build, custom, managed and persisted permissions; MCP and subagents). Until then it shows as *Partial*. The default above is unchanged.

## D-020 — 2026-10-25 — Go for M0 wave 2
**Pedro gave the go** for wave 2: M0-07 (stream perf, on the merged M0-05 `ClientHandle`) and M0-08 (browser screencast), both Sonnet 5.5, reviewed by Sol (cross-provider, D-015). Wave 3 (M0-09) still needs its own go.

## D-021 — 2026-10-25 — Everything paused: Tauri vs GPUI under consideration
**Decided by Pedro.** All work is paused while Pedro considers switching the UI from Tauri 2 + SolidJS to GPUI (Rust-native, the framework Zed uses).
- **M0-07** (stream perf) and **M0-08** (browser screencast, in fix round 1 after an approve-with-changes review) were stopped mid-task. Their work is committed as WIP on their branches.
- **Unaffected by the choice**: the contracts, the four agent adapters, the daemon/client and most of the CDP client (all UI-agnostic Rust, ~32k lines).
- **Affected**: the M0-06 shell code (the token design survives), M0-07's IPC question, M0-08's frontend, and the PLAN's web-library assumptions (CodeMirror, xterm.js, Shiki, elkjs, Kobalte/Corvu, CSS theming).
- **The orchestrator's recommendation** if GPUI stays on the table: a GPUI shell spike mirroring M0-06's checks (tokens, panes, 5k-message transcript, TTI and memory, plus screencast frames as images) before deciding. MonoCode's own Tauri→GPUI migration (`mc/migrate-monocode-to-gpui`) is prior art.

## D-022 — 2026-10-25 — Stay on Tauri for now
**Decided by Pedro**, after the GPUI discussion (D-021). Tauri 2 + SolidJS stays the UI stack for v1. The UI layer stays thin and the daemon protocol clean, so a native (GPUI) client remains possible later. The pause from D-021 stays in effect until Pedro says to resume: wave 2 (M0-07, M0-08) waits on his go.

## D-023 — 2026-10-25 — UI design direction (input for the design session)
**Pedro's requirements**, replacing the M0-06 directions, none of which he liked:
- Minimalist, light, calm, easy on the eyes; not overwhelming.
- Progressive disclosure: deep customization exists but appears only when you look for it.
- Settings: a simple view of the essentials; **Advanced** opens as a side pane, never a large popup full of information; extensible, so features add sections without clutter.
- Any chat, editor or database view can become **its own window** if wanted.
- Chats can be **organized by topic/theme** (groups or folders).
- **Window opacity setting**: fundamental, many users want it.

**Next step (not started; waits on Pedro's go)**: an Opus design session produces a clickable design artifact with 3–4 layout options (sidebar and chat grouping, settings plus the advanced pane, a popped-out window, light and dark). Pedro picks; the result becomes the M1 UI spec and token values (PLAN §3.20).

## D-024 — 2026-10-25 — UI direction: layout B "Floating spaces", Atrium Calm themes
**Chosen by Pedro** in the design session (Opus, `docs/design/ui-direction.md`).
- **Layout:** B, *Floating spaces*. It also takes C's centered file path in the editor header, and keeps B's inbox list.
- **Look:** near-monochrome greys with one ink accent; colour only where it carries meaning. References: Things/Bear/Craft for calm, Arc/Zed for minimal chrome.
- **Opacity:** both modes (background-only and whole window), the user picks.
- **Draft themes:** `docs/design/themes/atrium-calm-{light,dark}.toml`.
- **Prototype:** the "Atrium UI directions" artifact, artboard B.

This replaces the M0-06 directions; M0-06's token system and layout mechanics stay. **CR-02** (runtime window-opacity tokens, surface channel tokens, overlay state tokens, folding in CR-01) is a token-contract change proposal for the M1 contract phase. It needs Pedro's approval with the M1 contracts, as does the `macOSPrivateApi` distribution decision that transparency needs.

## D-025 — 2026-10-25 — Add M0-06b (layout B, opacity, pop-out windows) to M0
**Decided by Pedro.** M0-06 is not redone; its token system, layout mechanics and measurements stand. M0-06b de-risks what layout B adds: both opacity modes (CR-02), pop-out windows, and the performance of the floating-card look. **Worker: GPT-6.1 Sol; reviewer: Sonnet 5.5** (Pedro is short on Claude credits). Sol can't launch GUI apps in its sandbox, so the orchestrator runs the app and the measurements. Brief: `docs/agents/briefs/M0-06b-ui-shell-layout-b.md`. It runs with wave 2, so the D-021/D-022 pause still applies until Pedro says go.

## D-026 — 2026-10-25 — Resume: M0-06b and M0-08 (M0-07 stays paused)
**Pedro gave the go** to start M0-06b (Sol, reviewer Sonnet) and to resume M0-08's fix round 1 (Sonnet, from WIP `f50361e`). M0-07 stays paused (~65% done, WIP `c06628a`), and so does wave 3 (M0-09). The D-021 pause is lifted only for these two tasks.

## D-027 — 2026-10-26 — M0-06b handed from Sol to Opus
**Decided by Pedro**: Sol's M0-06b result was underwhelming. An Opus 5.5 subagent takes over the fix round. It fixes all 13 review findings, raises the design fidelity to `docs/design/ui-direction.md`, and runs the full measurement matrix and screenshots itself (it runs on the host). The cross-provider reviewer for Opus's work is Sol (read-only). Routing note: for UI/design-heavy frontend work, Sonnet/Opus outperformed Sol in M0 (M0-06 vs M0-06b).

## D-028 — 2026-10-26 — Idle memory budget is per main window; pop-outs add ~35 MB each
**Decided by Pedro.** The PLAN §4 app idle budget (< 150 MB) applies to the app with **one window**. Each popped-out window has its own WebKit content process and adds about 35 MB (M0-06b: 194–207 MB with three windows); that's acceptable. M1 doesn't need to cap or lazily create pop-outs for the budget, but it should still measure each window's cost and keep it from growing.

## D-029 — 2026-10-26 — M0-06b gets its final fix round (2/2) with Opus
**Decided by Pedro.** After Sol's second review (rework, 9 findings), Opus does the final round on exactly those 9 findings: the close-time edit race, the scroll flush on pop-out, TTI per contract §5 (paint and input), measurements under normal scheduling (no harness-only latency-critical activity), the vibrancy material cache, cold-matrix resilience, the reproduction command, a deterministic forced bring-back, and the font licence notices. Then it re-measures and is merged.

## D-030 — 2026-10-26 — Repo out of iCloud sync (`.nosync`); M0-09 launched
**Decided by Pedro.**
- **The problem:** `~/Documents` is synced by iCloud Drive, which kept creating "`file 2.md`"-style conflict copies while git and agents rewrote files. There were ~1,700 in the checkout and 7 inside `.git` (including a broken ref `origin/dev 2`). It also caused the "local changes to Cargo.lock" rebase interruptions, a stray `Sidebar 2.tsx` that would have broken a build, and 23 copies swept into pushed docs commits (removed in `cdab9cc`).
- **The fix:** `~/Documents/Harness` → `Harness.nosync` and `~/Documents/atrium-wt` → `atrium-wt.nosync`, which iCloud skips. Symlinks keep the old paths working. All copies were deleted (untracked only), `git worktree repair` run, `git fsck` clean. `.gitignore` now ignores `* [0-9].*`.
- **Rule for every machine** (in `docs/agents/README.md`): the repo and worktrees must not live in a cloud-synced folder.
- **M0-09** (wave 3, Flash) launched with updated inputs.

## D-031 — 2026-10-26 — M0 gate review by Astra
**Pedro approved launching GPT-6 Astra** (read-only, `codex exec -s read-only`) for the M0 gate review: security and architecture, starting from `docs/spikes/M0-findings.md`, on a frozen snapshot of `dev` (`666ce2d`). Argon is paused (D-015), so Astra reviews alone. Still to come for the gate: Pedro's hands-on checks, the partner's Linux checks (or an explicit deferral), decisions on CR-01 … CR-04 and `macOSPrivateApi`, then Pedro's sign-off (merge `dev` → `main`, push the code).

## D-032 — 2026-10-26 — M0-06b hands-on check: accepted as is
**Pedro**: the M0-06b build (layout B, Atrium Calm, opacity, pop-outs) "feels great for now, nothing to change". The hands-on gate check is done.

## D-033 — 2026-10-26 — Linux checks run by the partner after the M0 gate
**Pedro**: once M0 is closed, he hands the baton over (`scripts/handoff end`), and the partner runs the Linux/WebKitGTK checks (D-010) on their shift: blur fallback, opaque Linux mode, 60/120 Hz smoothness, TTI and memory for the shell, stream perf and screencast. They're explicitly **outside the M0 gate** and must be done before M1's UI work depends on them.

## D-034 — 2026-10-26 — No Mac App Store: `macOSPrivateApi` accepted
**Pedro** doesn't plan to ship through the Mac App Store. Tauri's `macOSPrivateApi` (needed for transparent windows / background-only opacity) is therefore accepted, and distribution is a notarized DMG (PLAN §5 M8). The CR-01 … CR-04 token and contract proposals are still decided in the M1 contract phase.

## D-035 — 2026-10-26 — M0 gate signed off; `dev` merged to `main`
**Signed off by Pedro (owner).** M0 is closed on Astra's verdict, *pass with conditions* (`reviews/M0-gate.md`), Pedro's hands-on check (D-032) and the corrected findings report (`docs/spikes/M0-findings.md`). `dev` is merged to `main` and all M0 code is pushed.
- **Conditions carried into M1** (`m1-must-fix.md`, "From the M0 gate review"): G1–G3 are blockers for freezing the M1 contracts (per-session enforcement and honest "hard deny" wording; the daemon's human-control authority; authoritative, single-use approvals). G4–G6 are majors (protocol changes incl. amended CR-03; performance statistics; Linux checks before M1 UI work merges).
- G1–G3 change approval and enforcement behaviour, so their defaults are Pedro's call (D-013).
- The Linux/WebKitGTK checks stay outside the gate and go to the partner (D-033).
- CR-01 … CR-04 are decided in the M1 contract phase. M1 starts only on an explicit go from the driver.

## D-036 — 2026-10-26 — Repo moved out of `~/Documents` (corrects D-030)
**Decided by Pedro.** The `.nosync` rename (D-030) didn't stop iCloud. After it, iCloud created 1,097 more conflict copies, including in `.git` (`index 4…7`, `AUTO_MERGE 6…8`) and in build output during a build. It also renamed the Codex spike's `src` folder to `src 4`, which is what made the 2026-10-26 rebase "local changes would be overwritten" glitch and the four missing files. No pushed commit was affected (exact-file staging; `fsck` clean).
- **The fix:** the repo is now `~/Harness` and the worktrees are in `~/atrium-wt`. There are no symlinks left in `~/Documents`. `git worktree repair` was run, and 1,473 conflict copies were quarantined in `~/Harness-icloud-copies` (Pedro deletes them).
- **Verified:** a full clean rebuild plus the workspace tests (231 passed, 0 failed, 1 ignored) produced no new copies.
- After a move, run `cargo clean`: test binaries keep the old `CARGO_MANIFEST_DIR` and fail on fixture paths.
- **Rule for every machine** (`docs/agents/README.md`): keep the repo outside any synced folder; a `.nosync` rename inside one is not enough.

## D-037 — 2026-10-27 — Linux measurement plan for the M0 spikes (G6) approved
**Approved by rodrigo (driver).** This approves the method for the D-033 checks. It's not a go to build, dispatch or measure; that needs its own go.
- **Where:** the orchestrator runs in a Debian distrobox on rodrigo's CachyOS laptop. Builds and measurements run on the host (`distrobox-host-exec`), against the host's WebKitGTK and Mesa, never in the container.
- **Rules:** release builds; one GUI app at a time under `flock /tmp/atrium-gui-measure.lock`; sweep for orphaned processes after each run. "Warm" means one discarded launch first, as on macOS.
- **ui-shell (layout B), 1 and 3 windows:**
  - opaque mode and disabled controls: `roundtrip` checks, plus a hands-on check with screenshots;
  - TTI: 10 warm launches per configuration, against 400 ms as a reference (PLAN §4 states that budget for macOS only);
  - memory: PSS summed over the app and its WebKit children at 10 s and 30 s, 3 launches per configuration, plus a 5-minute 1 Hz idle trace; RSS, USS and DRM GPU memory reported separately;
  - smoothness: rAF frames, 3 runs per configuration at 144 Hz and 60 Hz (120 Hz if offered), plus one set with compositing disabled; pass if every run's median fps is at least 97% of the refresh rate.
- **stream-perf:** `single` (3 runs at 144 Hz, 1 at 60 Hz), `multi` (3 runs), `memory` (one 300 s run). Typing stays synthetic, so input latency stays unproven.
- **browser-screencast:** `bench.sh`, 10 runs with Brave, plus 1 run at 2× scale. Chromium CPU and PSS are sampled from `/proc`.
- **Harness:** Linux branches in `measure.py` and `bench.py`, plus a `/proc` sampler. No app code changes without asking. No worker.
- **Machine answers (rodrigo):** shell zsh. Claude Code (all models), Codex and Google plans are all available on this machine; their limits aren't known. As in D-015, a worker that hits a limit is paused, not silently re-routed. Pedro's routing constraints (Argon paused, at most 3 Sol jobs at once) applied to his accounts and don't bind this machine.
- **Power:** the orchestrator chose **balanced on AC** for every run, since it's the default a user runs. The laptop was in power-saver on battery when this was recorded. Each run records the profile and AC state.
- **Still open:** fresh-launch TTI (needs sudo to drop caches) and a read-only Sol review of the harness before its numbers count.

## D-038 — 2026-10-27 — Linux measurements run on battery
**Decided by rodrigo (driver).** This replaces D-037's "balanced on AC": the charger isn't detected (`AC0` offline, battery discharging at about 20 W), and rodrigo can't plug in now, so the measurements run on battery with the balanced profile. rodrigo gave the go to measure this way. Each run records the power state. The report marks every number as "on battery", since firmware power limits on battery can lower CPU and GPU clocks. If the battery falls below 20%, runs stop. A repeat on AC power is a follow-up only if a result is borderline.

## D-039 — 2026-11-04 — M0 Linux checks finished (G6)
**Decided by rodrigo (driver).** The Linux/WebKitGTK checks of D-033 are finished (`docs/spikes/M0-linux-checks.md`):
- **Pass:** opaque mode (one hint still has macOS text, L1); stream-perf; screencast; 60 Hz frames on the `performance` profile.
- **Fail:** TTI (median 446–472 ms against 400, not a power-saving effect); memory, measured as PSS; 144 Hz (WebKitGTK renders content updates at 60 fps); 60 Hz on `balanced` on battery (3 sections).
- **Harness:** reviewed read-only by Codex, as D-037 required. Its two accounting bugs were fixed. The raw data shows the reported numbers weren't affected, so nothing was re-measured. Fresh-launch TTI (needs root) was dropped.

G6 is met: the checks are done before any M1 UI work merges. The failures aren't blockers for G6. They become M1 inputs, and three of them are Pedro's call: the Linux memory metric (L2), the TTI budget on Linux (L3) and high refresh (L10).

## D-040 — 2026-11-09 — Linux memory budget is measured as private PSS (L2)
**Decided by Pedro (owner).** On Linux, the PLAN §4 app idle budget (< 150 MB, one window) applies to **private PSS**: PSS without shared-library pages (anonymous memory plus private file pages), summed over the app and its WebKit processes. That's the closest match to macOS `phys_footprint`, which also leaves out shared system libraries. It's about 144 MB today (`M0-linux-checks.md` §2.5), so within budget.
- GPU memory (DRM fdinfo) is reported next to it and watched for growth. It has no budget yet, since there's no like-for-like macOS figure.
- Full PSS and RSS keep being reported for context. They aren't budgeted.
- Pop-outs (~75 MB PSS each on Linux, vs ~35 MB on macOS) are measured, not capped, as in D-028. M1 keeps each window's cost from growing.

## D-041 — 2026-11-09 — 400 ms TTI stays the goal on Linux; M1 profiles WebKitGTK startup (L3)
**Decided by Pedro (owner).** The 400 ms cold-start target applies to both platforms. On Linux it's a goal, not a gate, until profiling shows what's reachable: Linux TTI is measured and reported for M1 work, but a miss doesn't block a merge.
- M1 profiles WebKitGTK startup: the pre-JS block (main → JS, ~212 ms), SolidJS mount (~140 ms, about twice macOS), and the step from input-ready to first paint (~85 ms vs ~60 ms). Measured median today: 446–472 ms (`M0-linux-checks.md` §2.4).
- After that profiling, the driver decides whether 400 ms becomes a gate on Linux.

## D-042 — 2026-11-09 — 60 fps on every display for now; no 120 Hz promise (L10)
**Decided by Pedro (owner).** Atrium targets 60 fps on every display, which is what PLAN §4 asks for. Linux meets it cleanly, including on a 144 Hz monitor where WebKitGTK caps content updates at 60 fps (`M0-linux-checks.md` §2.3).
- No UI, docs or release notes promise 120 Hz or higher.
- Later, as a timeboxed task (not M1's critical path): find what caps WebKitGTK at 60 fps, and check macOS on a 120 Hz display (ProMotion or external). The spikes only ran on 60 Hz Mac screens.

## D-043 — 2026-11-09 — Go for the M1 contract phase; no Codex, so Sonnet and agy take its roles
**Decided by Pedro (driver).** Pedro gave the go for M1's contract phase only: contracts, test stubs and briefs. Dispatching workers needs its own go after he approves the contracts.

Pedro's Codex subscription has ended, so GPT-6.1 Sol and GPT-6 Astra are unavailable on his shifts. Argon's usage has reset, which ends D-015's pause. Routing until this changes (PLAN §8.2's pairing rule still holds: the reviewer is never from the author's provider):
- **Sol's work** (Rust daemon, store, client, policy engine) goes to **Sonnet 5.5**. Opus 5.5 is used as a worker only when a task needs it, such as a fix after two failed rounds or a contract-heavy task.
- **Astra's reviews** (contract review, gate review, security review) go to **Gemini 4 Argon**, read-only through `agy --mode plan`.
- **Cross-provider review** of anything Claude writes is done by Argon or Gemini 3.8 Flash, and Claude reviews anything agy writes.
- Argon keeps its M1 role (adversarial tests of the deny list and approval rules, socket permissions), and Flash keeps tests, fixtures and docs.
- Live Codex work (X1–X3) needs a Codex login. On rodrigo's shifts their Codex can be used, under the same rules.

`agy` is now 1.5.1. The worker policy hook was last verified on 1.4.7, so it is re-checked before the first agy worker runs (PLAN §8.7). *Update, same day:* re-checked on 1.5.1, and again on 1.5.3 after agy updated itself mid-session: `cargo` allowed, `.agents/` writes and `git push` denied. `scripts/doctor` now pins 1.5.3.

## D-044 — 2026-11-09 — Enforcement is per session; unverified coverage shows as Partial (G1)
**Decided by Pedro (owner, D-013).** Enforcement is a property of each session, not of a provider. Each session records a descriptor: effective level, reasons, provider and CLI version, and the tool coverage that was verified.
- Only two levels are shown: **Full** and **Partial**. Anything Atrium can't verify is Partial, with the reason shown, such as "plugin hooks not inspected" or "untested CLI version". Unknown coverage never shows as Full.
- The hard-deny list takes precedence only over calls Atrium intercepts. It is not a machine-wide prohibition, and the UI and PLAN §3.12 say so. They also keep three things apart: interception coverage (which calls Atrium sees), the policy decision (what it does with them) and OS isolation (the sandbox, the only thing that limits what allowed code does).
- `AgentAdapter::interception(&self)` becomes session-scoped in the M1 contract.

## D-045 — 2026-11-09 — Human-control commands come only from the verified Atrium app (G2)
**Decided by Pedro (owner, D-013).** The daemon separates two kinds of authority:
- **Agent and MCP connections** get a per-thread scope. They can never approve, answer a question, create or edit rules, or change settings.
- **Human-control commands** (resolving approvals, answering questions, rules, settings, policy presets) are accepted only on a connection whose peer process is the Atrium app binary. On macOS that's checked through the peer's code signature (audit token). On Linux it's the peer's `/proc/<pid>/exe`, checked against the installed app.
- The remaining limit is documented: an unconfined agent running as the same user can still do anything that user can, for example by modifying the app or the daemon's files. The sandbox is the real boundary. Peer checks raise the bar; they are not isolation.

## D-046 — 2026-11-09 — Approvals wait, are never auto-allowed, and expire with their turn (G3)
**Decided by Pedro (owner, D-013).** One authoritative approval state in the daemon validates and consumes each approval before any effect runs.
- An unanswered request waits while the agent is alive and is never auto-allowed. It expires when the turn ends, the agent exits, the daemon restarts or the provider times out. An expired or cancelled request can never authorize anything.
- **Allow once** is single use, bound to the session incarnation, the request, the tool, the canonical arguments and the policy context.
- An answer from a stale window or an old connection is rejected, and the window shows the request as expired.
- This promotes A4 and O2 to blockers wherever those adapters are promoted.

## D-047 — 2026-11-09 — Codex stays in M1; its live checks run on rodrigo's shift
**Decided by Pedro (driver).** M1 keeps Home chat with Claude Code and Codex. The Codex adapter is built against the recorded fixtures on Pedro's shifts. The live checks (X1–X3: file-change approval, the question mode, the `ProviderGated` matrix) run on rodrigo's shift with their Codex login. They're required before the M1 gate.

## D-048 — 2026-11-09 — Every UI task goes to Opus 5.5
**Decided by Pedro (driver).** Any UI job (SolidJS app, Tauri windows and bridge, tokens and themes, UI harnesses and screenshots) is done by **Opus 5.5** as a Claude Code subagent, not Sonnet. This follows M0-06b, where design fidelity only came right with Opus (D-027).
- In M1, that covers M1-09a (app shell) and M1-09b (Home chat, inbox, approvals, questions).
- Reviewers stay cross-provider: Gemini 3.8 Flash or Argon, with screenshots as evidence.
- At most one Opus UI worker at a time, besides the orchestrator.

## D-049 — 2026-11-09 — The M1 contract code is pushed to `dev` right away
**Decided by Pedro (driver).** The contract code (`crates/atrium-protocol`, `crates/atrium-agents/src/lib.rs`, the `atrium-core` and `atrium-host` signatures, the schema and test stubs) is pushed to `dev` as soon as it's committed, like the docs. It's the spec workers and the other driver build against. Worker code still reaches `origin` only at handoffs (D-005, D-007).

## D-050 — 2026-11-09 — Home policy defaults and the always-blocked list (M1 contract review)
**Decided by Pedro (owner, D-013)**, on Argon's M1 contract review (`reviews/M1-contracts.md` findings 3, 6, 10):
- **Always-blocked list (`HARD_DENY_DEFAULTS`)**: approved, expanded as Argon proposed:
  - agent and CLI tokens count as credentials (`~/.claude` credentials, `~/.claude.json`, `~/.codex/auth.json`, `~/.gemini/`, `~/.config/gcloud/`, `~/.git-credentials`, `~/.npmrc`), as does every private key in `~/.ssh/`; writing `~/.ssh/config` or `authorized_keys` is blocked;
  - force-push covers `dev`, `develop` and `trunk`, and any force-push without an explicit non-protected destination;
  - pipe-to-shell covers command and process substitution (`bash -c "$(curl …)"`, `sh <(curl …)`, `eval`, `source`);
  - Atrium's own data (database, WAL, snapshots, logs) can't be read either, and its config, service units and app binary can't be written;
  - privilege escalation adds `pkexec`, `run0` and `osascript … with administrator privileges`;
  - in Home, `.` and every folder above `~` count as outside the thread's folder.
- **Home's auto-allowed commands** (`HOME_READONLY_COMMANDS`): `ls`, `pwd`, `cat`, `head`, `tail`, `wc`, `file`, `stat`, `du`, `df`, `which`, `uname`, `date`, `whoami`, `tree`, `rg`, `grep`, and `git status|log|diff|show|branch|rev-parse|ls-files`. Never auto-allowed: anything with `$` expansion, globs, brace expansion, a newline, or `git -c`/`--config-env`/`--exec-path`. The always-blocked list applies on top.
- **Codex in Home** uses `sandbox=read-only` with `approval_policy=untrusted`, as verified in M0 (not `on-request`, under which Codex reads without asking).
- **Whole-home search asks**: in Home, a recursive search rooted at `~` itself (no subfolder) needs approval. Searches in a subfolder stay auto-allowed.

## D-051 — 2026-11-09 — M1 contracts approved and frozen (revision 3)
**Decided by Pedro (driver, owner per D-013).** `docs/contracts/m1.md` revision 3 and its code (protocol rev 3, `atrium-agents` `lib.rs` and `fixture.rs`, the `atrium-core` and `atrium-host` signatures, the schema and test stubs, commit `10b72bf`) are approved and frozen, after three Argon reviews (`reviews/M1-contracts.md` rework → `M1-contracts-rev2.md` rework → `M1-contracts-rev3.md` approve with fixes, fixes applied). This includes the security defaults revision 3 adds on top of D-050:
- Home's auto-allowed commands never match a line with a redirect other than fd duplication or output to `/dev/null`, or a leading `NAME=value`; they forbid `-f` for `file`, `rg` and `grep`, `tree -o/--output/-R` and `rg --hostname-bin`. `rg` and recursive `grep` ask unless every search root is a file or a folder strictly inside `~`.
- Reading `~/.ssh/config` is allowed (only writing it, and `authorized_keys`, is blocked), as D-050 said.
- On Linux, App authority needs `SO_PEERPIDFD` (kernel 6.5+); there is no `pidfd_open` fallback.
- Known limits stated in Settings: auto-allowed git reads trust each repository's own git config; exports turn the home path into `~` and keep the user name.

Changes from now on go through `docs/agents/change-requests.md`. Dispatching M1 workers needs its own go.

## D-052 — 2026-11-09 — CR-05 approved: documented macOS API for peer verification
**Decided by Pedro (driver).** Contract §4 now names `SecCodeCopyGuestWithAttributes` with `kSecGuestAttributeAudit` instead of the undocumented `SecCodeCreateWithAuditToken`, and states that unsigned dev builds compare the running (dynamic) code object's cdhash, never the static code on disk. No signature or behaviour change. macOS 11 is the stated minimum. From Sonnet's and Opus's M1-10 reviews; M1-10 implements it in its fix round.

## D-053 — 2026-11-09 — Claude fallback when Argon runs out of usage
**Decided by Pedro (driver).** Argon's usage is running low. If an Argon run fails (quota or otherwise), the task continues on a Claude model instead of waiting:
- reviews of Sonnet's work (M1-03's security review) go to Opus 5.5: still a fresh, independent reviewer, though not cross-provider;
- worker and fix rounds (M1-10's fixes) go to Sonnet 5.5, with Opus re-auditing any changed `unsafe` block.
The work done so far on the branch is kept; the Claude model picks up from the branch and the reviews.

## D-054 — 2026-11-09 — CR-06 approved, option (a): remembered command rules match exactly
**Decided by Pedro (driver, owner per D-013)**, on the Opus security review of M1-03 (`reviews/M1-03-policy.md` findings 3 and 12):
- "Always…" on a command now creates `RuleMatcher::CommandExact` (the whole argv). A remembered `rm -rf build` no longer allows `rm -rf build ~/Documents`. `CommandPrefix` rules can be created only in the rules editor.
- In `HOME_READONLY_COMMANDS`, `date` also forbids `-f`/`--file`, because GNU `date -f FILE` prints FILE's lines. This is stricter than D-050/D-051.
Applied to `atrium-protocol` (`policy.rs`, the serde shape test, `bindings/protocol.ts`) and contract §5 and §9. M1-03 implements it in its fix round. The M1-07/M1-08 approval UI shows the exact command.

## D-055 — 2026-11-09 — The orchestrator makes all changes inline (trial of Claude Fable 5)
**Decided by Pedro (driver).** From this shift, the orchestrator writes every change itself, in its own session, instead of fanning tasks out to workers. The orchestrator on Pedro's Mac is now Claude Fable 5 (`claude-fable-5-2`), and Pedro wants to see how it does. He accepts that this is slower than parallel workers.
- While this holds, it replaces the fan-out step of PLAN §8 and the worker routing of D-043, D-048 and D-053 on Pedro's shifts. It doesn't bind rodrigo's shifts.
- Unchanged: the frozen M1 contract and the change-request process, an explicit go from the driver for each phase, work on `dev` only, and the push policy (D-005, D-007).
- **Still open:** the go for the second-wave tasks, and who reviews work the orchestrator wrote itself (PLAN §8.2 wants a reviewer from another provider).

*Update, 2026-11-10:* both open points are settled by D-056.

Housekeeping the same day, asked for by Pedro: the stale `claude/design-ui-direction-6c0810` worktree and branch (content already on `dev` as `ea3a1f3`) and the five merged first-wave `agent/*` branches were removed. They existed only on Pedro's Mac.

## D-056 — 2026-11-10 — Go for the second wave of M1, inline, with a Flash review per task
**Decided by Pedro (driver).** Pedro gave the go to start the second wave. Under D-055 the orchestrator (Claude Fable 5) writes each task itself, one at a time, in this order: M1-11 (history export), M1-06 (client), M1-05 (`atriumd`), M1-07 and M1-08 (Claude and Codex adapters), M1-09a and M1-09b (app shell, Home chat), M1-13 (adversarial tests, with the M1-03 leftovers).
- **Review:** every task is reviewed read-only by **Gemini 3.8 Flash** (`agy`, through `scripts/agent-run`) before it's merged into `dev`. That keeps the review cross-provider (PLAN §8.2). It replaces the reviewers in contract §15 and D-053 on Pedro's shifts while D-055 holds.
- Each task still gets a short brief (scope, owned paths, Definition of Done), which is what the reviewer checks against, and its own branch `agent/fable/<task-id>` and worktree, merged after the review.
- **Still open, before M1-07:** whether remembered command rules are bound to a folder (`path_scope`) or stay global with "in any folder" in the approval UI (`reviews/M1-03-policy-round2.md`, finding h).

## D-057 — 2026-11-10 — rodrigo's shift: the orchestrator writes inline too, with a Flash review per task
**Decided by rodrigo (driver).** D-055 and D-056 now hold on rodrigo's shifts as well: the orchestrator (Claude Fable 5, on rodrigo's machine) writes each second-wave task itself, in D-056's order, and Gemini 3.8 Flash reviews each one read-only before it's merged into `dev`. This replaces the contract §15 worker routing on rodrigo's shifts while it holds.
- rodrigo's go covers continuing the second wave from where Pedro's shift stopped: M1-06's review and merge, then M1-05.
- **Put off, by rodrigo:** the Linux leftovers (M1-10's Linux paths run live, Codex's live checks X1–X3 from D-047). They stay owed on a later rodrigo shift and don't block the second wave.

## D-058 — 2026-11-10 — CR-07: points 2 and 3 approved, point 1 put off until after the M1 gate
**Decided by rodrigo (driver), who left the choice to the orchestrator; Pedro was present.** The reasons are the orchestrator's.
- **Point 3, approved (wording only).** `wire.rs` states that once the daemon has answered a `Subscribe` or processed an `Unsubscribe`, it sends no event, `ReplayDone` or `SubscriptionLagged` of an earlier subscription to that thread on that connection, frames already queued included. A `Subscribe` whose cursor is beyond the thread's last event is answered with `ErrorCode::Invalid`; an unknown thread with `UnknownThread`. The client already depends on this, so M1-05 must do it either way; M1-13 tests it.
- **Point 2, approved.** New `ServerMessage::ThreadRemoved { thread_id }` on the control lane, sent to inbox subscribers when a thread is archived, whoever archived it. It is one small additive message, and without it a second window or a later CLI leaves a dead thread in the list until the next reconnect.
- **Point 1, put off.** No `ReadEvents` in M1. It changes the `Store` trait, `SqliteStore`, the daemon and the client's cache, and M1 works without it: a thread loads by replay and the client keeps up to 64 MiB of folded history per thread, which is far more than a normal thread. The command is additive, so it can come later without breaking M1 clients. Looked at again after the M1 gate, with the measured load time of a large thread against the real daemon (contract §14).
- Applied on `dev` after M1-06 is merged and before M1-05's brief: `wire.rs`, the serde shape test, `bindings/protocol.ts`, the contract's wording, and the client's handling of `ThreadRemoved`.

## D-059 — 2026-11-11 — Go for M1-09a, M1-09b and M1-14, ahead of M1-07 and M1-08
**Decided by rodrigo (driver).** rodrigo gave the go for the app shell (M1-09a), the Home chat UI (M1-09b) and the Linux task (M1-14), in that order. This changes D-056's order: the adapters (M1-07, M1-08) come after. The dependencies allow it (contract §15: M1-09a needs M1-06, M1-09b needs M1-09a, M1-14 needs M1-05 and M1-09a; all merged or in this go).
- **How:** as D-057: the orchestrator (Claude Fable 5) writes each task inline on its own branch and worktree, and Gemini 3.8 Flash reviews it read-only, with screenshots as evidence (D-048's review rule), before it's merged into `dev`.
- **What it means for M1-09b:** until M1-07 and M1-08 are merged, `atriumd` has no real provider. The Home chat is built and tested against the daemon's `AgentLaunch::Fake` agent and the client's scripted-daemon tests. A live chat with Claude Code or Codex is checked when the adapters land; that check stays owed for the M1 gate.
- **Open questions of `docs/design/ui-direction.md` §9, settled in the M1-09a brief by the orchestrator** (the driver can overturn them): Instrument Sans and Geist Mono stay the bundled defaults; Home is a chat like any other, pinned as a tile; Linux gets client-side window controls on the right of the same frame; topic management (§4) is not in M1, whose threads are all Home threads, and the sidebar shows one list.
- **Not covered by this go:** M1-07, M1-08, M1-08L, M1-13, and the decisions still waiting (CR-08, CR-09, CR-10).

## D-060 — 2026-11-12 — Model routing while Argon and Codex are out of usage
**Decided by Pedro (driver).** Argon and Codex are both out of usage. Until that changes, work routed to them, or to the other GPT models, goes to a Claude agent or to Flash:
- **Gemini 4 Argon** → a Sonnet 5.5 agent. This extends D-053 to every Argon job.
- **Codex** (`codex exec`, any model) → a Sonnet 5.5 agent.
- **GPT-6 Astra** → Opus 5.5.
- **GPT-6.1 Sol** → Sonnet 5.5, or Gemini 3.8 Flash through `agy`.
- Gemini 3.8 Flash reviews through `agy` (D-056, D-057, D-059) are unchanged.

Pedro took over from rodrigo's shift (2026-11-12) and asked to continue where it stopped: finish M1-09a under D-059.

## D-061 — 2026-11-12 — CR-11 approved: `unsafe` in the app's macOS module
**Decided by Pedro (driver).** `unsafe_code` is allowed in `app/src-tauri/src/macos.rs` only (macOS-only module, `#![allow(unsafe_code)]`); the workspace lint stays `deny` everywhere else. Every block carries a `// SAFETY:` comment. Today there are four: three dereferences of Tauri's `NSWindow` pointer (`set_alpha`, `apply_to_new_window`, `window_number`) and the accessibility observer registration. An Opus 5.5 audit of the four blocks is required before M1-09a is merged (as for M1-10, D-053). Any new `unsafe` in the app needs its own change request.

## D-062 — 2026-11-12 — Parallel workers again on Pedro's shifts; go for M1-09b, M1-07 and M1-13
**Decided by Pedro (driver).** Pedro asked for parallel work (up to six agents at once, contract §15's cap) and chose which tasks start now.
- **D-055 ends on Pedro's shifts.** The orchestrator dispatches workers again (PLAN §8 fan-out), routed by D-060. It still writes small fixes and integration itself.
- **Go:**
  - **M1-09b-home-chat**: Opus 5.5 worker (contract §15, D-048), reviewed by Gemini 3.8 Flash with screenshots. It starts from M1-09a's branch tip before M1-09a is merged and rebases onto `dev` after M1-09a's merge.
  - **M1-07-claude-adapter**: Sonnet 5.5 worker. Reviewed by Gemini 3.8 Flash (cross-provider, D-056) instead of Argon.
  - **M1-13-adversarial**: Sonnet 5.5 worker (Argon → Sonnet, D-060), reviewed by Opus 5.5 (contract §15). It includes the M1-03 and M1-05 leftovers listed for it.
- **Not in this go:** M1-08 (Codex adapter), M1-08L, M1-14 (Linux, needs a Linux machine; go already given in D-059).
- **Remembered command rules stay global** (D-056's open point), with "in any folder" shown in the approval UI. This is the orchestrator's default, given with the M1-07 option; Pedro can overturn it before M1-09b's approval UI is reviewed.

## D-063 — 2026-11-12 — OpenCode gets its own adapter, ahead of the generic ACP adapter
**Decided by Pedro (driver).** OpenCode is the provider Pedro will actually use. It settles M0-04's open design point (O11): OpenCode gets its **own adapter over `opencode serve`** (HTTP API, per-session permission rules, model and `variant` per prompt), instead of going through the generic ACP adapter. The generic ACP adapter stays in the plan for Goose and other ACP agents, after OpenCode.
- **When:** M2, as planned for ACP (PLAN §5), OpenCode first. Not pulled into M1: the M1 contract is provider-agnostic (`AgentAdapter`, per-session enforcement, the gate), so the adapter is additive and needs no change to the frozen contract, the protocol or the UI.
- The M0-04 fixtures and the must-fix items O1–O10 carry over where they still apply. Free hosted OpenCode models stay `untrusted` by default (PLAN §3.21).
- PLAN.md updated: providers table, architecture sketches, §3.2, §5 (M2), the open questions, the routing row, the milestone table.

## D-064 — 2026-11-12 — D-060 and D-062 bind Pedro's shifts only
**Decided by Pedro (driver).** The usage limits behind D-060 (Argon and Codex out of usage) are Pedro's accounts, not rodrigo's. So:
- **D-060's model routing** and **D-062's way of working** (parallel workers routed to Claude, Flash and Opus reviews in place of Argon and Codex) apply **on Pedro's shifts only**.
- **On rodrigo's shifts the original workflow holds**: contract §15's routing and reviewers (Argon, Codex/Sol, Astra where they're named), PLAN §8, and rodrigo's own decisions (D-057, D-059). This stays true unless rodrigo decides otherwise and records it here.
- What D-062 decided about tasks still holds for everyone: the go for M1-09b, M1-07 and M1-13, and remembered rules staying global. On a rodrigo shift, the remaining work and reviews of those tasks follow his routing.

## D-065 — 2026-11-12 — rodrigo's shift: parallel workers again, Fable 5.2 takes Opus 5.5's role
**Decided by rodrigo (driver).** The Fable inline trial is over on rodrigo's shifts as well.
- **D-057 ends.** The orchestrator dispatches workers again (PLAN §8 fan-out, up to six agents at once per contract §15). It still writes small fixes and integration itself. D-059's go and task order stand; only who writes the code changes.
- **Claude Fable 5 (`claude-fable-5-2`) takes every role that Opus 5.5 holds** on rodrigo's shifts: the orchestrator (D-001), the UI worker (D-048, at most one at a time besides the orchestrator), the `unsafe` audits (D-053, D-061), the escalation and contract-heavy worker (D-047), and the reviews contract §15 or D-062 give to Opus (M1-13's review).
- **Everything else follows D-064:** contract §15's routing and reviewers (Sonnet 5.5, Argon, Codex/Sol, Astra, Flash) on rodrigo's accounts. A worker that hits a usage limit is paused, not silently re-routed (D-047). PLAN §8.2's cross-provider rule is unchanged: Fable is Anthropic, so its work is reviewed by Gemini or GPT models, not by Sonnet or Opus.
- **In-flight tasks on rodrigo's shifts:** M1-09b continues with a Fable worker from `agent/opus/M1-09b-home-chat` (new branches named `agent/fable/<task-id>`); M1-13's review goes to Fable. Pedro's shifts are unchanged (D-060, D-062, D-064).

## D-066 — 2026-11-12 — rodrigo's go: continue M1-09b, M1-07 and M1-13 with workers; brief for M1-14
**Decided by rodrigo (driver).** rodrigo gave the go for the wave the orchestrator (Claude Fable 5.2) proposed at the start of the shift, routed by D-065:
- **M1-09b-home-chat**: a Fable 5.2 worker (Claude subagent) continues from the partial handoff. Review: Gemini 3.8 Flash with screenshots. On this machine the GUI runs, the screenshots and the benches are on Linux; the macOS screenshots and the macOS startup gate of its brief stay owed to a Pedro shift.
- **M1-07-claude-adapter**: a Sonnet 5.5 worker (Claude subagent) finishes it. Review: Gemini 4 Argon, as contract §15 says (Flash was D-062's stand-in on Pedro's shifts).
- **M1-13-adversarial**: Gemini 4 Argon through `agy` (contract §15) writes the second part: the daemon and host adversarial tests, and the engine fixes for findings 1, 2, 7 and 8 (S-items in `m1-must-fix.md`), which change no contract and no default. Review: Fable 5.2 (D-065). Finding 6 stays with CR-12 (Pedro, D-013).
- **M1-14-linux**: the orchestrator writes the brief now. Its dispatch waits until M1-09b is not using the GUI lock, and is covered by D-059's go.
- **Branches:** the three tasks continue on their existing branches (`agent/opus/…`, `agent/sonnet/…`) whatever model works on them. This is the orchestrator's reading of D-065's note on branch names, chosen to avoid deleting pushed branches; the driver can overturn it.
- **Before any `agy` worker:** the hook check of `HANDOFF.md` is re-run, because `agy` here is 1.5.7 and the tested version is 1.5.3.
- **Not covered by this go:** M1-08, M1-08L, and the decisions that wait for Pedro (CR-09, CR-12) or a driver (CR-08, CR-10).

*Update, same day (orchestrator):*
- The `agy` 1.5.7 hook check passed (Flash, scratch worktree): `cargo --version` allowed, a write to `.agents/` and `git push` denied by the hook. `scripts/doctor` now names 1.5.7 as the tested version.
- M1-14 is split, as M1-09 was: **M1-14a-linux-host** (M1-10's four Linux review findings, a live run of the Linux paths, L8; no GUI, no app file; Sonnet 5.5, reviewed by Argon) is dispatched now under D-059's go; **M1-14b-linux-app** (L1, L2 harness, L3 profiling, M1-09a's and M1-09b's runs on Linux; Fable 5.2, reviewed by Flash) waits for M1-09b's merge, because M1-09b owns `app/src/**` and `app/scripts/**`.

## D-067 — 2026-11-13 — CR-08 and CR-10 approved; the stale M1-09a worktree removed
**Decided by rodrigo (driver).**
- **CR-08, approved:** `Store::launch(&ThreadId) -> StoreResult<Option<NewThread>>`, so a resumed thread keeps the effort and preset it was started with. M1-05's workaround (Home preset, no effort on resume) goes when it lands.
- **CR-10, approved:** `Store::unfinished_incarnations() -> StoreResult<Vec<(ThreadId, u32)>>`, so recovery closes an unfinished incarnation of an archived thread and can clear a process record whose incarnation already ended. M1-13's finding 12 (a failed closure in recovery leaves `sessions.process` set) is looked at in the same change.
- Both add a method to the frozen `Store` trait and change no existing one. They are applied on `dev` as one task (brief `M1-15-store-launch-recovery`), after M1-13 is merged, because it touches `atrium-daemon`'s recovery, which M1-13's new tests cover.
- **Housekeeping, asked for by rodrigo:** the worktree `~/atrium-wt/M1-09a-app-shell` on rodrigo's machine was removed on 2026-11-13 (`git worktree remove`). M1-09a is merged into `dev` (`1d8d9ca`); the worktree was clean when removed (the untracked `skills/` folder seen in it on 2026-11-12 was already gone). The local branch `agent/fable/M1-09a-app-shell` (at `b35ea1c`, eight commits behind its pushed branch) and `origin/agent/fable/M1-09a-app-shell` were left as they are.

## D-068 — 2026-11-13 — Gemini 4 Hydrogen takes Gemini 3.8 Flash's place
**Decided by rodrigo (driver).** Gemini 4 Hydrogen, through `agy`, is used wherever the plan or an open task names Gemini 3.8 Flash: the high-volume utility work of PLAN §8.1 and §8.2 (tests, fixtures, docs, exploration, triage), the cheap end of the escalation ladder (§8.3), and the cross-provider reviews given to Flash (contract §15, D-056, D-057, D-059, D-066: today M1-09b's and M1-14b's reviews, with screenshots).
- **Model id:** `gemini-4-hydrogen-medium` (`agy models` also lists `low`, `high` and `xhigh`). Medium is the orchestrator's default, as it was for Flash; the driver can change it.
- **Updated:** PLAN §8 (roster, routing table, ladder, limits, the launch table), the briefs of M1-09b and M1-14b, the status board, `routing.md`.
- **Left as written:** the frozen M1 contract's task table, earlier decisions, finished briefs, reviews and session logs. Where one of them gives Flash a role that is still open, it reads Hydrogen.
- **Not changed:** PLAN §3.17's example of Atrium's own default routing (`agy:gemini-3.8-flash-medium`), which is the product's default and not this build's roster.
- **Limits and policy:** Hydrogen takes Flash's limit of four at once (§8.4). The worker policy hook depends on the `agy` version, not on the model, so the 1.5.7 check (D-066) stands; Hydrogen's first run is watched for tool names the policy doesn't know.
- **Pedro's shifts:** his own decisions that name Flash (D-056, D-060, D-062) are his to change, as D-064 says for routing. Until he does, Flash stays available on his shifts.
- Hydrogen has no scoreboard yet: `routing.md` starts a row for it, and its first reviews are read with that in mind.


## D-069 — 2026-11-14 — rodrigo's shift: Opus 5.5 is the orchestrator again; more work goes to Gemini 4 Hydrogen
**Decided by rodrigo (driver).** rodrigo asked to go back to the original orchestration set-up, change nothing else, and give Gemini 4 Hydrogen every task the orchestrator judges it can handle.
- **D-065's model swap ends.** Claude Opus 5.5 (`claude-opus-5-5`) takes back, on rodrigo's shifts, every role D-065 gave Claude Fable 5.2: the orchestrator (D-001, PLAN §8.1, §8.7), the UI worker (D-048, at most one at a time besides the orchestrator), the `unsafe` audits (D-053, D-061), the escalation and contract-heavy worker (D-047), and the reviews given to Opus (contract §15, D-062). This is PLAN §8 as written. Fable 5.2 has no standing role on rodrigo's shifts; the driver can bring it back.
- **The rest of D-065 stands:** parallel workers (D-057 stays ended), routing by contract §15 and D-064, a worker that hits a usage limit is paused, not re-routed. PLAN §8.2's cross-provider rule: Opus is Anthropic, so its work is reviewed by Gemini or GPT models. D-066, D-067 and D-068 stand. Open tasks keep their branches; a new Opus branch is `agent/opus/<task-id>`.
- **Gemini 4 Hydrogen (`gemini-4-hydrogen-medium`, through `agy`), on rodrigo's shifts** (the orchestrator's judgment): besides its PLAN §8.2 rows (tests, fixtures, docs, exploration, triage) and the reviews D-068 gave it (M1-09b, M1-14b):
  1. **M1-14a's fix round 1, close-out.** The Sonnet worker stopped at the account's 5-hour limit after findings 1–3 (`823aa7e`..`2cd28c3`). Hydrogen does the review's finding 4 (`perf.rs`'s 60 s idle window holds the daily `VACUUM INTO` snapshot, so the L8 samples are not 60 s after the last activity: fix the window and take the L8 numbers again, raw output in the report), re-runs the DoD and writes the handoff's fix-round section. The nit (`PF_FORKNOEXEC` for `PF_RANDOMIZE`) is already fixed (`2cd28c3`). Argon's re-review follows, as D-066 says.
  2. **M1-13's third part, its tables (step 5 of the brief).** Before the fixes, Hydrogen writes the regression table (every input of `reviews/M1-13-adversarial.md` with the verdict the review expects) and the table of ordinary lines with the verdict each has on `dev`, on the task's branch, test files only. They fail where the review says the branch is wrong. The Opus worker then does the fixes and checks the tables, as the owner of the code under test (§8.2). Worker rule 6 holds.
  3. **The M1-05 late-fix review's test gaps** (`reviews/M1-05-daemon-late-fixes.md`: the full-storage test can't tell the new rule from the old; the `write_loop` gaps): a tests-only task in new `crates/atrium-daemon/tests/` files. It needs a brief and the driver's go.
  4. **Orchestrator utility work:** triage of failing check output, codebase questions, first drafts of summaries. The orchestrator checks what comes back.
- **Not Hydrogen's** (security, contracts, frontier or specialist work): M1-07's fix round 2 (Sonnet; left: new finding 7 and what follows it), M1-13's fixes (Opus) and its re-review (Argon), M1-15 (Sonnet, Argon review), M1-14b (Opus), M1-09b's remaining UI work and the fixes its screenshots call for (Opus), `unsafe` audits, contract changes, gate reviews.
- Hydrogen has no scoreboard yet: its first run (M1-14a's close-out) is watched for tool names the policy hook doesn't know (D-068), and `routing.md` gets a row per task.
- **Pedro's shifts are unchanged** (D-060, D-062, D-064).
- **Not a go:** this decision routes work. Items 1 and 2 are parts of tasks D-066 already covers, item 3 is new; the orchestrator dispatches none of them until the driver says so.

## D-070 — 2026-11-14 — rodrigo's go: resume the paused workers, Hydrogen's first task included
**Decided by rodrigo (driver).** The three workers stopped by the usage limits on 2026-11-14 resume, routed by D-069:
- **M1-09b-home-chat:** an Opus 5.5 worker (Claude subagent) continues from `c884a76` and the handoff on the branch.
- **M1-07-claude-adapter:** a Sonnet 5.5 worker finishes fix round 2: item 7 (`live` checked before `Redeem`/`Question` are fed; separate id namespaces), item 8 (the five helper keys count as command keys), the DoD and the handoff. Then Argon's review round 3.
- **M1-14a-linux-host:** Gemini 4 Hydrogen (`gemini-4-hydrogen-medium`, `scripts/agent-run agy`) closes fix round 1 (D-069 item 1). Its first run is watched. Then Argon's re-review.
- **Not in this go:** M1-13's third part (Hydrogen's tables and the Opus fixes), the M1-05 test-gap task, M1-14b, M1-15.

*Update, same day (orchestrator):* `agy` on the host is now 1.5.8. Before the Hydrogen worker, the hook check of `HANDOFF.md` was re-run with Hydrogen in a scratch worktree (`M1-00-hookcheck-1.5.8`, removed afterwards): `cargo --version` allowed, a write to `.agents/probe.txt` and `git push` denied by the hook, no file written. `scripts/doctor` names 1.5.8 as the tested version. Hydrogen used the tool name `write_file`, which the policy already knows.

## D-071 — 2026-11-14 — M1-07 escalates to Gemini 4 Argon, reviewed by GPT-6.1 Sol
**Decided by rodrigo (driver).** M1-07's review round 3 is rework again (`reviews/M1-07-claude-adapter-round3.md`): the `Glob`/`Grep` subject, open since round 1, still reaches Allow on credentials (two blockers, one major). Both automatic fix rounds are used, so the task escalates across providers (PLAN §8.3): the author was Sonnet 5.5, the next attempt is **Gemini 4 Argon** (`gemini-4-argon-high`, through `agy`), and its work is reviewed by **GPT-6.1 Sol** (`gpt-6.1-sol`, `codex exec -s read-only`). The orchestrator offered Astra (reviewed by Argon) as its first choice; rodrigo chose Argon, who found the holes.
- **Same branch and worktree** (`agent/sonnet/M1-07-claude-adapter`, D-066's reading on branch names), same owned paths.
- **The orchestrator's design rule for the subject** (in the brief's "Escalation" section): stop expanding and bounding arbitrary patterns; accept only a small, explicit grammar and make everything else `Unknown` (which asks). Ordinary patterns (`**/*.rs`, `src/**/mod.rs`, `*.{ts,tsx}`, `src/{a,b}/mod.rs`, `*.[ch]`, `*.[a-z]`) must keep their Allow in Home.
- The policy engine's side (P1 in `m1-must-fix.md`) stays with `atrium-core`'s owner.

## D-072 — 2026-11-14 — M1-09b merged into `dev` with its macOS checks owed
**Decided by rodrigo (driver).** M1-09b-home-chat is merged into `dev` at `8e7dffd` after the Gemini 4 Hydrogen review (round 1 approve with changes, fixed by the orchestrator; round 2 approve). Its status is partial only for what this machine can't do:
- **Owed to a Pedro shift (macOS):** the screenshots in both themes, the `startup_bench.py` gate (median < 400 ms, p90 < 450 ms, idle < 150 MB `phys_footprint`) and the §14 streaming run.
- **Owed to M1-07 (a real provider):** approvals and questions end to end, "Always…" from a live request, the daemon's stale refusal, Resume, real markdown and usage, a probed agent in Settings.
- **Linux idle memory over 150 MB is not this task's:** M1-09a's shell measures 219–223 MiB private PSS on the same machine and script (M1-09b: 212–216 MiB). It goes to M1-14b (L3 profiling) and a gate decision.
- **Open for the drivers, not decided here:** how §14's frame statistic reads on Linux (144 Hz display, 1 ms rAF timestamps; the worker proposes "frames that skip an update", 0.1–0.3 % measured) and batching events in `bridge.rs` (about 10,000 webview script runs a second at 10k tokens/s).
- The merge unblocks M1-14b (it waited for M1-09b's `app/src/**` and `app/scripts/**`); its dispatch still needs a go.

## D-073 — 2026-11-14 — Pedro's shifts: Gemini 4 Hydrogen takes the Flash and Argon jobs
**Decided by Pedro (driver).** In Pedro's tests Gemini 4 Hydrogen performs better than Gemini 4 Argon in most cases. On **Pedro's shifts**:
- **Every `agy` Flash job goes to Hydrogen** (`gemini-4-hydrogen-medium`, through `scripts/agent-run agy`). This confirms D-068 for his shifts.
- **Every Gemini 4 Argon job goes to Hydrogen too**: work, reviews and escalations. This replaces the Argon → Sonnet 5.5 routing of D-053 and D-060 on his shifts. The orchestrator picks the effort level per job: `medium` by default, `high` for security, `unsafe` and escalation work, which is what Argon used (`gemini-4-argon-high`, D-071).
- The rest of D-060 is unchanged on Pedro's shifts: Codex → Sonnet 5.5, Astra → Opus 5.5, Sol → Sonnet 5.5 or, where Flash was the alternative, Hydrogen.
- **Open tasks this changes, when they run on Pedro's shift:**
  - M1-07's escalation (D-071, Argon, reviewed by Sol) runs on Hydrogen `high`, reviewed by Sonnet 5.5 (Sol → Sonnet, D-060). Hydrogen and Sonnet are different providers, so the review stays cross-provider.
  - Argon's reviews of M1-15, of M1-14a's re-review if still open, and of M1-13's re-review go to Hydrogen.
- **Rodrigo's shifts keep his own routing** (D-064, D-066 to D-071) unless he decides otherwise.
- Hydrogen's limit is four at once (D-068). Its `routing.md` rows track how it does on the Argon-class work.

## D-074 — 2026-11-14 — Pedro's shifts: security-test writing goes to Claude, Hydrogen takes Claude work it can do
**Decided by Pedro (driver).** `scripts/agy-policy.py` stays as it is: it refuses path-like text (`~…`, `../`, absolute paths outside the worktree) in file contents too. So work that has to write such text goes to Claude workers. To balance the load, Gemini 4 Hydrogen takes Claude-bound work it can do within the policy. This refines D-073 on Pedro's shifts.
- **To Claude (they write credential paths as test data):**
  - **M1-07's escalation (D-071):** an **Opus 5.5** worker. The author was Sonnet, so this is a step up the ladder, not a change of provider.
  - **M1-13's third part:** the regression and ordinary-line tables go to a **Sonnet 5.5** worker, the fixes to **Opus 5.5** (as D-069).
- **Reviews of that work stay cross-provider: Gemini 4 Hydrogen `high`, read-only.** The review is returned as the agent's final message and the orchestrator writes it to `reviews/<id>.md`, because the policy would refuse a review file that quotes the inputs.
- **To Hydrogen, from Claude** (the orchestrator's judgment of what it can do: Rust or TypeScript work run with `cargo`/`pnpm`, no credential literals, no GUI):
  - **The M1-05 late-fix test gaps** (tests only, `crates/atrium-daemon/tests/`; `reviews/M1-05-daemon-late-fixes.md` findings 1 and 4). Needs a brief. Reviewed by Sonnet 5.5.
  - **M1-15-store-launch-recovery** (CR-08 and CR-10, once M1-13 is merged): Hydrogen `high` instead of Sonnet, reviewed by Opus 5.5. If its tests need path-like literals, that part goes back to Claude.
  - Hydrogen's PLAN §8.2 rows (fixtures, docs, exploration, triage) and the orchestrator's utility work, as on rodrigo's shifts (D-069).
- **Not Hydrogen's:** anything that needs `python3` or a GUI (the `agy` allowlist has neither), so M1-09b's macOS checks stay with the orchestrator; security tests and fixes (above); contract changes.

## D-075 — 2026-11-14 — Pedro's go: M1-07 escalation, M1-13 tables, M1-05b, M1-09b's macOS checks
**Decided by Pedro (driver).** Pedro said "start all" for the work D-074 routed:
- **M1-07-claude-adapter, escalation:** an Opus 5.5 worker on `agent/sonnet/M1-07-claude-adapter`, from the brief's "Escalation" section. Review by Gemini 4 Hydrogen `high`.
- **M1-13-adversarial, third part, step 5's tables:** a Sonnet 5.5 worker writes the regression and ordinary-lines tables, commits and stops. The Opus fixes (items 1–4 and 6) follow on the same branch once the tables are in, as part of this go.
- **M1-05b-daemon-test-gaps** (new brief): Gemini 4 Hydrogen `medium`, reviewed by Sonnet 5.5.
- **M1-09b's owed macOS checks (D-072):** run by the orchestrator on Pedro's Mac.
- Not in this go: M1-15 (waits for M1-13's merge), M1-14b (Linux), M1-08.

## D-076 — 2026-11-14 — Pedro's shifts: Gemini 4 Hydrogen first
**Decided by Pedro (driver).** Hydrogen is fast and cheap, so on **Pedro's shifts** it is the default worker. This extends D-073 and D-074; `scripts/agy-policy.py` is unchanged.
- **Every new task, review or follow-up goes to Gemini 4 Hydrogen** (`medium`; `high` for security, `unsafe` and escalation work) unless it falls under one of these, which keep their Claude routing (D-060, D-074):
  - it needs `python3`, a GUI or another command outside the `agy` allowlist;
  - it writes path-like text the policy refuses (credential paths as test data, security tables);
  - it is a security fix, an `unsafe` change or a contract change;
  - Hydrogen has already failed it (the PLAN §8.3 ladder goes to Claude next).
- **Reviews stay cross-provider:** Hydrogen reviews Claude's work; Claude (Sonnet 5.5 by default, Opus 5.5 for security) reviews Hydrogen's.
- **Work already running keeps its worker** (M1-07 escalation and M1-13 fixes on Opus, M1-05b on Hydrogen with a Sonnet review).
- At most four Hydrogen jobs at once (D-068). The orchestrator says in each brief header why a task did *not* go to Hydrogen when it doesn't.
- Rodrigo's shifts keep his own routing (D-064).

## D-077 — 2026-11-14 — Pedro's go: M1-05c-snapshot-seam
**Decided by Pedro (driver).** Go for the follow-up the M1-05b review named (`reviews/M1-05b-daemon-test-gaps.md` §5): a test-only store hook in the daemon's `Options` and a test of the snapshot-ordering rule, plus the review's two test nits. Gemini 4 Hydrogen `medium` (D-076), reviewed by Sonnet 5.5. Brief `M1-05c-snapshot-seam.md`.

## D-078 — 2026-11-14 — An uncertain cwd keeps dev's verdict under Any rules and FullAccess
**Decided by Pedro (driver).** M1-13's third part (`253c7f4`) makes Home ask when the engine can't know the cwd (after `;`, `||`, `pushd`, `popd`, `cd -`, `cd $VAR`), and prefix, exact and path-glob rules can't cover such a line. **`Any` rules and the FullAccess preset keep `dev`'s behaviour:** they still allow on an uncertain cwd, so a line like `cd -; cat id_rsa` is Allow under them. FullAccess and `Any` mean "don't ask me"; the hard denies on direct credential paths still apply. The orchestrator had recommended asking instead; Pedro chose to keep `dev`'s behaviour. The M1-13 handoff's "Left" item for the owner is closed by this decision.

## D-079 — 2026-11-14 — Pedro's go: M1-13 fourth round (rework) on Opus
**Decided by Pedro (driver).** The third part's re-review (`reviews/M1-13-adversarial-third-part.md`, Gemini 4 Hydrogen `high`) says **rework**: five blockers (inputs reaching Allow) and two majors (new false hard denies). Go for a rework round by the same Claude Opus 5.5 worker on `agent/sonnet/M1-13-adversarial` (security fixes stay with Claude, D-074), table test first for every input the review names, then a Hydrogen `high` re-review. The review's item 8 is settled by D-078 and is not reopened. The review's minor (fuzz bound) and nit (ignore reason wording) are in this round too.

## D-080 — 2026-11-14 — Pedro's go: M1-13 fifth round, another fix round on Opus
**Decided by Pedro (driver).** The fourth round's re-review (`reviews/M1-13-adversarial-round4.md`, Hydrogen `high`) says **rework**: seven blockers and one major family of false hard denies. The orchestrator offered a change of approach (a fail-closed shell grammar, with Any/FullAccess-only gaps documented as known limits); Pedro chose **another fix round** of the same kind, by the same Claude Opus 5.5 worker, table test first, then a Hydrogen `high` re-review.
- This goes past PLAN §8.3's two automatic fix rounds without changing provider: the next rungs (Argon, Astra) are out of use on Pedro's shifts, and Hydrogen can't write these tests through the `agy` policy (D-074). Recorded as a deliberate exception.
- The re-reviewer gets the previous reviews copied into its worktree's scratch area, since the policy refused the absolute path last time.

## D-081 — 2026-11-14 — Pedro's go: M1-13 sixth round, fix the root causes
**Decided by Pedro (driver).** The fifth round's re-review (`reviews/M1-13-adversarial-round5.md`, Hydrogen `high`) says **rework**: seven blockers (none reaching Allow in Home with no rules) and one major family of false hard denies (a compound command inside a `cd X && …` chain). The reviewer judged six of the seven to be neighbours of the previous fixes and listed seven mechanisms to generalise. Go for a sixth round by the same Claude Opus 5.5 worker that fixes each **mechanism**, not each spelling, with tables of neighbouring spellings, then a Hydrogen `high` re-review. Same exception to PLAN §8.3 as D-080.

## D-082 — 2026-11-14 — Pedro decides CR-09, CR-12, CR-13, CR-14, CR-15
**Decided by Pedro (driver).** None of these is dispatched yet: each needs a go for the task that implements it.
- **CR-09, approved.** In `attention::next_state`, `Signal::Recovered { cleanup: Unverified }` moves `Ended` and `Interrupted { cleanup: Verified }` to `Interrupted { cleanup: Unverified }` (`Failed` keeps its message). Contract §8 wording to change with it. Natural home: M1-15 (daemon recovery).
- **CR-12, Ask, not hard-deny** (the orchestrator recommended hard-deny). The credential stores outside `HARD_DENY_DEFAULTS` that M1-13 finding 6 lists (`~/.cargo/credentials.toml`, `~/.pypirc`, `~/.pgpass`, `~/.vault-token`, `~/.azure/accessTokens.json`, `~/.aws/sso/cache/*`, `~/.config/git/credentials`, shell history files, `~/.env`), and `git show`/`git cat-file` of a credential-named path, are **sensitive**: Home never auto-allows them and asks; a remembered rule may allow them; they are not hard-denied. Contract §9 and the Settings text that lists what is protected change with it. It touches `crates/atrium-core/src/policy/**`, so it is done after M1-13 merges. This closes the decision part of must-fix S1; the fix itself is still owed before the gate.
- **CR-13, approved as proposed.** `AgentLaunch::Fake` gains `approval_at_ms` and `question_at_ms`, both off by default, so the gate and live checks can drive approvals and questions without a real provider.
- **CR-14, approved as proposed.** `notify_approval`, `notify_question` and `notify_failed` are named in contract §8 and validated like `KEEP_RUNNING_SETTING`; the daemon skips a kind whose switch is `false`; the note in `app/src/ui/Settings.tsx` goes when it lands.
- **CR-15, approved: `DaemonCommand::DeclineQuestion { thread_id, incarnation, request_id }`**, checked by the ledger like `AnswerQuestion`, resolved as `RequestOutcome::Cancelled`, with the adapter passing the provider's own "dismissed" answer on; the question card gets a "Decline" button besides "Stop the turn".
- CR-13, CR-14 and CR-15 change the wire or the contract: they go through the protocol bindings check (`scripts/check-protocol-ts`) and a contract revision note.

## D-083 — 2026-11-14 — Pedro's go: M1-16 (CR-13, CR-14, CR-15); contract revision 3.1
**Decided by Pedro (driver).** Go for M1-16-requests-and-notifications: CR-13 (the fake agent raises an approval and a question), CR-14 (per-kind notification switches) and CR-15 (`DeclineQuestion`), as D-082 decided them. Gemini 4 Hydrogen `high` (D-076), reviewed by Sonnet 5.5. Brief `M1-16-requests-and-notifications.md`.
- The orchestrator wrote **contract revision 3.1** (`docs/contracts/m1.md`): the five CRs of D-082 in §6.2, §8 and §9, each marked "(rev 3.1)".
- **Orchestrator's call, for Pedro to overturn:** `PROTOCOL_VERSION` goes from 1 to 2, because `DeclineQuestion` is a command a version-1 daemon doesn't know; an app and a daemon of different versions then meet as `Incompatible` and §10's replacement runs, instead of the command failing at random.
- CR-09 goes into M1-15; CR-12 into a policy task after M1-13 merges.

## D-084 — 2026-11-15 — rodrigo's shifts adopt Pedro's routing (D-073, D-074, D-076)
**Decided by rodrigo (driver).** rodrigo asked to copy Pedro's agent routing and use it on his own shifts. From this shift on, **rodrigo's shifts route work exactly as Pedro's do**:
- **Gemini 4 Hydrogen first** (D-076): every new task, review or follow-up goes to Hydrogen through `scripts/agent-run agy` (`medium`; `high` for security, `unsafe` and escalation work), unless it needs `python3`, a GUI or another command outside the `agy` allowlist; writes path-like text the policy refuses; is a security fix, an `unsafe` change or a contract change; or Hydrogen already failed it. Those keep their Claude routing.
- **Hydrogen takes the Flash and Argon jobs** (D-073), work, reviews and escalations.
- **Security-test writing goes to Claude** (D-074); Hydrogen takes the Claude work it can do within the policy.
- **The rest of D-060 that D-073 kept**: Codex → Sonnet 5.5, GPT-6 Astra → Opus 5.5, GPT-6.1 Sol → Sonnet 5.5 or Hydrogen. rodrigo's accounts are not out of usage, so he can bring Codex, Sol or Argon back for a task by saying so.
- **Reviews stay cross-provider:** Hydrogen reviews Claude's work; Claude (Sonnet 5.5 by default, Opus 5.5 for security) reviews Hydrogen's. At most four Hydrogen jobs at once (D-068).
- **Kept from rodrigo's own decisions:** Opus 5.5 is the orchestrator (D-069), parallel workers (D-065), a worker that hits a usage limit is paused, not re-routed.
- **Replaces** D-064's "the original workflow holds on rodrigo's shifts" and D-069's Hydrogen list; both shifts now follow the same routing. Pedro's later routing decisions do not carry over automatically: each driver records his own.

## D-085 — 2026-11-15 — rodrigo's go: M1-14b-linux-app
**Decided by rodrigo (driver).** Go for M1-14b-linux-app (brief `briefs/M1-14b-linux-app.md`, D-059, D-066), unblocked by M1-09b's merge (D-072).
- **Worker: Claude Opus 5.5** (Claude subagent), not Hydrogen: the task needs a GUI and `python3`, both outside the `agy` allowlist (D-076's first exception). Branch `agent/opus/M1-14b-linux-app` (D-069), worktree `../atrium-wt/M1-14b-linux-app`.
- **Review: Gemini 4 Hydrogen `medium`, read-only**, with the numbers and screenshots (cross-provider, D-084).
- **Added to the brief:** the Linux idle memory (M1-09a's shell 219–223 MiB, M1-09b 212–216 MiB private PSS, gate 150 MB) is part of L3: say where the memory goes and what is reachable.
- **Not in this go:** batching events in `bridge.rs`, the §14 frame-statistic wording on Linux and the idle-memory gate itself: those stay open decisions; the worker brings numbers for them.

*Update, same day (orchestrator):* `agy` on the host is now 1.5.9. Before the review, the hook check of `HANDOFF.md` was re-run with Hydrogen in a scratch worktree (`M1-00-hookcheck-1.5.9`, removed afterwards): `cargo --version` allowed, a write to `.agents/probe.txt` and `git push` denied by the hook, no file written; tool names `run_command` and `write_file`, both known to the policy. `scripts/doctor` names 1.5.9 as the tested version. A first review launch had started before the check; it was stopped within a minute, and its worktree was clean.

## D-086 — 2026-11-15 — rodrigo's go: M1-07b-proc-drop-linux (N7)
**Decided by rodrigo (driver).** Go for fixing N7: on Linux, a Claude adapter `Proc` dropped outside a runtime hangs its thread for ever, and `claude_adapter`'s test binary never ends. The brief is `briefs/M1-07b-proc-drop-linux.md`. **Gemini 4 Hydrogen `high`** (D-084: Rust run with `cargo`, no credential literals, no GUI; `high` for process-lifecycle work), reviewed by **Sonnet 5.5**, read-only. Branch `agent/hydrogen/M1-07b-proc-drop-linux`.

*Update, same day (orchestrator):*
- **The reviewer changed from Sonnet 5.5 to Opus 5.5.** The fix adds an `unsafe` `waitid` block in `atrium-host`, and D-053 gives every changed `unsafe` block there an Opus audit. Opus is still a different provider from the author.
- **Review verdict: approve** (`reviews/M1-07b-proc-drop-linux.md`).
- **The orchestrator re-ran the checks on the branch:** fmt, workspace clippy, `claude_adapter` 5/5, and `cargo test --workspace` (495 passed, 0 failed, 1 ignored). All clean.

## D-087 — 2026-11-15 — Pedro's go: M1-16 review and the owed macOS checks, in parallel
**Decided by Pedro (driver):** "do both paralel".
- **M1-16-requests-and-notifications review:** Claude Sonnet 5.5, read-only (cross-provider: the author is Hydrogen), on `99e227e`. It checks what the worker didn't run: the 20-run loops, `scripts/check-protocol-ts`, the bindings file, contract §6.2/§8 rev 3.1, the Claude decline's shape and owned paths.
- **macOS checks, run by the orchestrator (no worker):** `cargo test -p atrium-host -p atrium-agents` on `dev` (M1-07b's `terminate_blocking` on macOS); M1-09b's `startup_bench.py` and `stream_bench.py --runs 3` under `lockf`; the font-preload TTI check. The benchmarks run only while no build is going, so they wait for the reviewer's compiles.
- **Not in this go:** M1-13 (resume, redo or fail-closed), N8, the daemon's silent exit, M1-08.

## D-088 — 2026-11-15 — Pedro's go: resume M1-13's sixth round; M1-08 to Hydrogen
**Decided by Pedro (driver):** "resume round six of m13, also dispatch m1-08 to hydrogen".
- **M1-13 sixth round (D-081) resumes** from the work-in-progress commit `87d6679` (not reset to `5a8c57c`), by the same Claude Opus 5.5 worker, whose conversation is continued. The plan is the branch handoff's "To resume": finish items 2, 4 and 5, then 1, 6 and 7, the "Sixth round" tables, the DoD; then a Hydrogen `high` re-review. Same recorded exception to PLAN §8.3 as D-080 and D-081.
- **M1-08-codex-adapter: Gemini 4 Hydrogen `high`** (D-076; `high` because approvals are redeemed through the policy gate), replacing Argon in the brief. **Review: Opus 5.5, read-only** (cross-provider; Opus because of the gate path). Branch `agent/hydrogen/M1-08-codex-adapter`, worktree `../atrium-wt/M1-08-codex-adapter`. No live Codex run (the brief's X1–X3 stay for a live task).
- **Effect on D-087:** the macOS benchmarks wait until both builds are quiet.

## D-089 — 2026-11-15 — Pedro's go: M1-16 fix round
**Decided by Pedro (driver):** "Yes, fix round". The Sonnet review (`reviews/M1-16-requests-and-notifications.md`) asked two fixes before merge: the fake approval must run `echo synthetic` as the contract says, and a test must pin that Allow redeems the ticket (the "skip `gate.redeem`" mutation survives). The same Hydrogen `high` worker also takes the minors that are its to fix (the racy wait in `requests_fake.rs`, the two untested edges, a silent skip when `question_ticket` returns `None`, and the handoff's wrong "blocked" notes). The contract's missing `RequestResolved` detail stays with the orchestrator. The orchestrator checks the fixes (the mutation re-run) and merges; no second review unless the fixes go beyond these.

## D-090 — 2026-11-15 — Pedro's go: start M1-15 now, ahead of M1-13's merge
**Decided by Pedro (driver):** "start m1-15 for now".
- **M1-15-store-launch-recovery: Gemini 4 Hydrogen `high`** (D-074, D-076), **reviewed by Opus 5.5**, read-only. Branch `agent/hydrogen/M1-15-store-launch-recovery`, from `dev` after M1-16's merge. It carries CR-08, CR-10, M1-13's finding 12, N1–N3 and now **CR-09** (D-082), whose code is `attention::next_state` plus a daemon test.
- **The brief's "M1-13 merged" dependency is waived.** M1-13's adversarial tests (its recovery tests among them) aren't on `dev`, so the worker can't run them. When M1-13 merges, the orchestrator runs them against M1-15's branch before M1-15 merges. M1-15 doesn't touch `policy/**`, so the two branches shouldn't conflict in code.
- The brief was rewritten for this shift: the Linux-container rules became the `agy` policy's, and CR-09 was moved from "out of scope" to step 0.

## D-091 — 2026-11-15 — Pedro's go: the small items (contract erratum, N8, N9)
**Decided by Pedro (driver):** "lets fix those small itens".
- **Contract erratum (rev 3.1, §6.2):** the sentence on an adapter that can't dismiss a question named a `RequestResolved` detail that doesn't exist. It now says: `RequestResolved { outcome: Cancelled }`, then `Error { fatal: false }` saying the provider can't dismiss a question, then the turn is interrupted. No wire change. Written by the orchestrator, found by M1-16's review.
- **N8 → M1-07c-leader-sigkill: Claude Opus 5.5** (D-076's exception: process-signal code in `atrium-host`, possibly `unsafe`), **reviewed by Gemini 4 Hydrogen `high`**. Brief `briefs/M1-07c-leader-sigkill.md`.
- **N9 (new in `m1-must-fix.md`, the daemon's silent exit) → M1-17-daemon-start-refusal: Gemini 4 Hydrogen `medium`**, reviewed by Sonnet 5.5. Brief `briefs/M1-17-daemon-start-refusal.md`.
- **Not in this go:** the macOS benchmarks and font-preload A/B (D-087; they still wait for a quiet machine).

## D-092 — 2026-11-15 — Pedro's go: M1-13 seventh round
**Decided by Pedro (driver):** "Seventh round". The round-6 re-review (`reviews/M1-13-adversarial-round6.md`, Hydrogen `high`) says rework but converging: six blockers (none reaching Allow in Home with no rules), one major false hard deny. The same Claude Opus 5.5 worker fixes each by its invariant, not its spelling (the review's "Convergence assessment"), with tables of neighbouring spellings, then a Hydrogen `high` re-review. Same recorded exception to PLAN §8.3 as D-080, D-081 and D-088.

## D-093 — 2026-11-15 — Pedro's go: M1-08 fix round
**Decided by Pedro (driver):** "Yes, fix round". The Opus review (`reviews/M1-08-codex-adapter.md`: approve with changes) asked eight things before merge. The same Hydrogen `high` worker does them, after the orchestrator merged `dev` into its branch (`4af4b39`; the worker policy refuses `git merge`), because the branch predated M1-16 and doesn't compile on `dev` without handling `DeclineQuestion`. The orchestrator checks the fixes (re-running the two surviving mutations); a second Opus look only if the approval path changes beyond the review's asks.

## D-094 — 2026-11-15 — Pedro: review M1-15 and M1-17
**Decided by Pedro (driver).** After stopping the first M1-15 review ("dont"), Pedro said "yeah you can review both". M1-15 gets its Opus 5.5 review as D-090 planned, restarted from the beginning; M1-17 gets its Sonnet 5.5 review as D-091 planned. Both read-only, in scratch clones that are deleted afterwards.

## D-095 — 2026-11-15 — Pedro's go: M1-17 fix round; the daemon keeps its logs-folder check
**Decided by Pedro (driver):** "Fix, keep the check". The Sonnet review (`reviews/M1-17-daemon-start-refusal.md`) found that a start racing a daemon already starting now parks the client in `Failed` (F1, major), and that the new `secure_dir(logs_dir)` in `Daemon::start` is a new refusal rather than the fix (F2). **Pedro keeps that check**: a daemon refuses an insecure logs folder however it was started (the orchestrator had recommended dropping it). The same Hydrogen `medium` worker fixes F1 and the minors F3–F5, and corrects the handoff's diagnosis (the silence was the launcher's). The orchestrator checks the fixes and merges.

## D-096 — 2026-11-15 — Pedro's go: M1-13 eighth and last round
**Decided by Pedro (driver):** "make a eight last round". The round-7 re-review (`reviews/M1-13-adversarial-round7.md`) said rework (five blockers, one major); the orchestrator's check against `dev` showed none of the blockers is a regression (`dev` gives the same verdicts, 9 lines are stricter on the branch) and the only regression is the major M6 (a false hard deny on `ag --filename-pattern`/`ack --match`). The same Claude Opus 5.5 worker fixes M6 first, then the five blockers by invariant, runs the 20-run loops, then a Hydrogen `high` re-review. **This is the last fix round:** after it, whatever the review says, the orchestrator brings M1-13 to Pedro for a merge decision, with anything left written down as known limits (not regressions against `dev`) and a follow-up policy task. Same recorded exception to PLAN §8.3 as D-080 to D-092.

## D-097 — 2026-11-15 — Pedro's go: M1-15 fix round
**Decided by Pedro (driver):** "Yes, fix round". The Opus review (`reviews/M1-15-store-launch-recovery.md`: approve with changes) asked for: the recovery regression fixed (a non-archived thread stopped while its provider was starting, then a daemon crash, is never closed and can stay `Ended` with an unverified process) with a test; three behaviour changes documented (`SessionEnded` clears `process`; a stored fatal `Error` stops the session; an archived incarnation with no events is still never closed); two doc comments fixed. The same Hydrogen `high` worker does them; the minors it can fix in its paths too. The orchestrator checks the fix (the regression test must fail on `cc8978d`), resolves the contract text conflict with `dev` when merging (keep both sentences), and merges.

## D-098 — 2026-11-15 — Pedro's go: fix M1-13's major 5, then merge
**Decided by Pedro (driver):** "Fix M5, then merge". This ends M1-13's rounds (D-096).
- **The fix.** The round-8 review's only regression against `dev` is major 5: `searches_cwd` strips `rg`'s `-L`/`--follow` before pairing flags with values, so it swallows a value (`rg -e -L safe_sub`, `rg -rL pat safe_sub`, `rg -g -L pat safe_sub`, `rg -f -L safe_sub`, `rg --file -L safe_sub`, `rg -e --follow safe_sub`). With a folder linked into `~/.ssh` in the cwd, these become a hard deny.
  - The same Opus worker fixes only that, with a test per form.
  - The orchestrator checks that the test fails on `b336b2c` and that the six forms match `dev`'s verdicts, then merges and runs the full checks.
- **Known limits, not fixed before the merge.** Blockers 1–4 of `reviews/M1-13-adversarial-round8.md` are marked "same as dev" by the reviewer. They are recorded as known limits for a follow-up policy task, together with CR-12 and P1.

## D-099 — 2026-11-15 — Pedro's go: M1-18 policy follow-up
**Decided by Pedro (driver):** "Start policy task". M1-18-policy-followup (`briefs/M1-18-policy-followup.md`) takes:
- CR-12: the credential stores that ask (contract §9 rev 3.1);
- P1: search globs that leave their roots;
- K1–K4: M1-13's round-8 blockers 1–4, left as known limits by D-098.

**Routing:**
- Worker: Claude Opus 5.5. The tests need credential paths as literals (D-074), and it is security work.
- Review: Gemini 4 Hydrogen `high`, read-only, cross-provider.

**The bar:** no line becomes more permissive than `dev`, and no new hard deny lands on an ordinary command (the lesson of round 8's major 5).

**Not included:** K5 and the other ignored findings (4, 5, 10, 11).

## D-100 — 2026-11-16 — Pedro: escaping search globs are allowed under FullAccess and Any rules
**Decided by Pedro (driver):** "Allow there".
- **Where they're allowed.** P1's search globs that can leave their roots, and whose expansions can't hit the hard-deny list, keep `dev`'s Allow under FullAccess and under an Any rule. Examples: `../other/*.rs`, `/etc/*.conf`.
- **Elsewhere it is unchanged.** They still ask in Home and under prefix rules. They are still hard-denied when an expansion can hit the hard-deny list, and a rule's deny still wins.
- **When it lands.** M1-18 makes this one change in `engine.rs::evaluate`, with tests, after its Hydrogen review. That way the reviewer reads a fixed tree, and the change can ride with any review fixes.

## D-101 — 2026-11-16 — Pedro's go: M1-18 fix round on Hydrogen, review on Argon
**Decided by Pedro (driver):** "yes but run the fix round on hydrogen itself, review on argon".

**The fix round.** Gemini 4 Hydrogen `high` works on the same branch (`agent/opus/M1-18-policy-followup`), with `reviews/M1-18-policy-followup.md` as its input. It fixes:
- the performance regression (`lex_depth` re-lexing nested `$(...)`): back within the fuzz and garbage test limits, close to round 8's times;
- the three same-as-`dev` gaps: P1 `**` then `..`; K1 `env` with unknown options; CR-12 multi-part relative globs and git pathspec magic;
- the minors where cheap;
- D-100: escaping globs that can't hit the hard-deny list are allowed under FullAccess and an Any rule.

**The review.** Gemini 4 Argon `high`, read-only. Author and reviewer are both Gemini models, a recorded exception to cross-provider review (PLAN §8), Pedro's call. This also lifts D-015's pause on Argon for this review.

**Known constraint (D-074).** The `agy` policy refuses credential paths as literals. If a test can't be written for that reason, the worker lists the exact line and expected verdicts in its handoff, and the orchestrator (Claude) adds those tests before the merge.

## D-102 — 2026-11-16 — Pedro: land the font preload for now
**Decided by Pedro (driver):** "lets keep it for now, we can drop it later if the gaps is still this small".
- **What landed.** The five `<link rel="preload">` lines from M1-14b's report (`docs/spikes/M1-linux-checks.md`) are in `app/index.html`, before `boot.js`. The orchestrator landed them.
- **Checked.** `pnpm build` maps them to the same five hashed font files the CSS uses, with no duplicates. Typecheck passes and the 264 app tests pass.
- **What the measurements showed.**
  - Linux: −57 ms median TTI, the reason to keep it.
  - macOS (`docs/spikes/M1-macos-checks.md`): no measurable gain, within ±6 ms on a busy machine.
- **Revisit:** drop it later if a quiet re-measure still shows a gap this small.

## D-103 — 2026-11-16 — Pedro's go: Hydrogen workers for the small open fixes; old branches cleaned
**Decided by Pedro (driver):** "launch hydrogen workers for those small code fixes, also i think there are some old branches in git that were suposed to be deleted".
- **M1-19-host-supervision** (`briefs/M1-19-host-supervision.md`): N3, N6 and N10, all in `atrium-host` `supervise.rs`, so they make one task.
  - Worker: Gemini 4 Hydrogen `high`.
  - Review: Opus 5.5, because these paths sit beside `unsafe` `libc` calls (D-053), and it keeps the review cross-provider.
  - Linux-only paths go to rodrigo's next shift.
- **What doesn't go to Hydrogen now, and why:**
  - P2 needs a new `SessionGate` call to withdraw a ticket, which is a contract change (§5). It goes to a CR if it ever bites.
  - S5, S7, S8, S11 and K5 are in the policy files M1-18 is changing, and their tests need credential literals the `agy` policy refuses (D-074). They go to Claude after M1-18 merges.
- **Branches:**
  - The local `agent/*` branches already merged into `dev` are deleted locally.
  - Remote `agent/*` branches go once `origin/dev` contains them.
  - The orchestrator recorded the deletions in the session log.

## D-104 — 2026-11-16 — Pedro: more freedom for Hydrogen, more tasks in parallel
**Decided by Pedro (driver):** "hydrogen wont make the same mistakes as flash, you can give it a little more freedom, run more of the pending tasks, and break them off in multiple agents to acelarate the process".

**The worker policy (`scripts/agy-policy.py`), loosened by the orchestrator** (tested against 16 sample calls):
- **File tools** check only the arguments that name a path, no longer the content being written. Tests may now contain `~/.ssh`, `../` or credential paths as literals. This lifts D-074's routing reason for test writing. Paths outside the worktree, and `.agents/`, are still refused.
- **Shell:**
  - loops are allowed (`for … do … done`, `seq`, `sleep`, `time`), so workers can run their own 20-run checks;
  - also allowed: `python3`, `scripts/check-protocol-ts`, `scripts/doctor`;
  - read-only git is allowed (`ls-tree`, `cat-file`, `merge-base`, `rev-list`, `shortlog`, `describe`).
- **Still refused:** network tools, nested shells, command substitution, `~` and `../` in command lines, and `git push`/`merge`/`rebase`/`switch`.

**New tasks, in parallel with M1-19** (Hydrogen `high`, within the limit of four Hydrogen jobs):
- **M1-20-gate-audit** (`briefs/M1-20-gate-audit.md`): a read-only, evidence-backed check of PLAN's M1 scope, contract rev 3 and the promotion additions against `dev`, for the gate review.
- **M1-21-demo** (`briefs/M1-21-demo.md`): the gate demo. It is scripted end to end with the fake agent, comes with a written live-demo script, and is reviewed by Sonnet 5.5.

**Waiting on M1-18's merge** (same policy files): S5, S7, S8, S11, K5, and the Settings list of protected paths (CR-12). Hydrogen now takes these too.

## D-105 — 2026-11-16 — Pedro: M1-18's last round is fail-closed, then merge
**Decided by Pedro (driver):** "Fail-closed round".

**Why:** the Argon review of fix round 1 (`reviews/M1-18-policy-followup-round2.md`) found no Allow regression against `dev`. It did find new spellings around K1, P1 and CR-12, the same convergence pattern as M1-13.

**What fix round 2 does** (Gemini 4 Hydrogen `high`; review Gemini 4 Argon `high`, as D-101):
- **Stop parsing new spellings and fail closed.** Whatever the parser can't fully read counts as unknown:
  - an `env`/`command` invocation with any option it doesn't know: its payload is read in every way, or the line asks;
  - a glob with `$`, `\`, `?` or a character class that could stand for a dot or a slash, or a path that isn't canonical: treated as possibly escaping and possibly naming a store;
  - git pathspec magic it can't fully strip: treated as naming whatever follows.

  The hard-deny check still runs on everything that can be read.
- **Fix the rest:** major 4 (an `Allow` path rule at a higher scope masking a lower `Deny` under D-100) and minor 5 (`split_words` and the lex cache).

**After the round:** whatever the Argon review says, the orchestrator brings M1-18 to Pedro for a merge decision, with anything left recorded as a known limit.

## D-106 — 2026-11-16 — Orchestrator, under Pedro's D-104 go: M1-22, `atriumd` registers its adapters
- **The finding.** M1-20's gate audit (`reviews/M1-20-gate-audit.md`, blocker 1) found that the built `atriumd` registers no agent adapters: `main.rs` never fills `Options::adapters`. Only the tests do. The orchestrator confirmed it in the code. So a real Home chat with Claude Code or Codex can't start, and no test runs the real binary with a native launch.
- **The task.** It is a blocker and a small fix, inside D-104's "run more of the pending tasks":
  - M1-22-daemon-adapters (`briefs/M1-22-daemon-adapters.md`) goes to Gemini 4 Hydrogen `high`, reviewed by Sonnet 5.5;
  - it adds a test against the real binary.
- **Left for Pedro.** The audit's other gaps are UI surfaces PLAN lists for M1 that `dev` lacks:
  - export, rename and archive actions;
  - the rules editor, and the Settings safety disclosures (including CR-12's list);
  - the enforcement details view;
  - batch approve/deny;
  - `⌘⇧J`.

  Whether each lands in M1 or moves to M2 through a CR is Pedro's call. Also his: the Linux idle-memory gate, and the open S5/S7/S8/S11.

## D-107 — 2026-11-16 — Pedro: M1-19 adds the drain wait before merging
Pedro chose to add the Opus reviewer's optional fix before merging M1-19: in `kill_recorded`, when the recorded leader is gone, wait up to `GROUP_DRAIN_TIMEOUT` for the group to drain (no signal sent) before the single `group_is_empty` check. Verified still requires `ESRCH`. Hydrogen runs the fix round. Whatever N3 root cause 1 leaves after that stays a known fail-safe limit, measured on Linux by rodrigo (100+ runs). The orchestrator also sent M1-21 into a fix round on Hydrogen for the Sonnet review's findings, under D-104.

## D-108 — 2026-11-16 — Pedro: M1-22 fixes the GUI `PATH` before merging
The M1-22 Sonnet review found that `atriumd` started from the GUI app or as the login service inherits launchd's minimal `PATH`, so `claude` and `codex` aren't found and a real Home chat fails. Pedro chose to fix it in M1-22 rather than defer it to M8. The fix: `atriumd` appends well-known install dirs that exist (`~/.local/bin`, `~/.claude/local`, npm/bun/cargo bins, `/opt/homebrew/bin`, `/usr/local/bin`) after the inherited entries, with a switch (`ATRIUM_NO_PATH_EXTRAS`) so tests can't reach a real CLI. Reading the login shell's `PATH` is left as a possible follow-up. Hydrogen runs the fix round. Also recorded: M1-19 merged into dev (`f11193d`) on Pedro's go.

## D-109 — 2026-11-16 — Pedro: the missing M1 UI lands in M1, built by an Opus agent
The M1-20 gate audit's UI gaps are built now, in M1, not moved to M2: thread rename, archive, export and end-session actions; batch approve/deny; `⌘⇧J`; the rules editor; the Settings safety disclosures (hard-deny list, `git config` limit, same-UID boundary; the CR-12 list after M1-18 merges); the enforcement details view. Pedro asked for a Claude Opus 5.5 worker ("do it now, launch an opus agent"), so this task runs on Opus instead of Hydrogen. Review is cross-provider, on Argon. Brief: `briefs/M1-23-ui-gaps.md`. M1-18's merge decision stays open ("Not yet").

## D-110 — 2026-11-16 — Pedro: one more M1-18 round for what Argon's round-3 review left
D-105 said fix round 2 was the last one. After Argon's review of it (rework; no regression vs dev; gaps all same as dev or stricter), Pedro chose "Not yet" on the merge and then asked to fix what's left on Hydrogen before deciding: the glob normalizer gaps (`*/..`, dot-and-slash classes, brace overflow, `ASK_TREES` probes), unbounded wrappers (split `-S` arguments, `security`/`secret-tool`/interpreters, every wrapper not only `env`/`command`), a cap on glob variants, and the two new Home asks. Same rules: nothing more permissive than dev, no new hard deny on an ordinary line. The review after this round goes to Argon, then the merge decision to Pedro.

## D-111 — 2026-11-16 — Pedro: the open M1 gate decisions
Pedro decided the open gate items:
- **Linux idle memory:** the Linux gate is < 165 MB private PSS (measured 158.7–160 MB, WebKitGTK's floor); macOS stays < 150 MB. Contract §14 and PLAN updated.
- **Linux TTI (D-041):** a gate on Linux too, with the macOS statistic (30 warm launches, median < 400 ms, p90 < 450 ms), measured from `main`, starting at load < 2.5 with no build running, spawn → TTI reported beside it.
- **§14 frame statistic on Linux:** with whole-millisecond rAF timestamps, "over 16.7 ms" reads as a frame over 1.5 × the refresh interval; p99 ≤ 33 ms unchanged.
- **Batching in `bridge.rs`:** now, in M1 (deliveries batched per animation frame).
- **A damaged message in an export:** export with the message marked damaged (CR-16).
- **S5, S7, S8, S11 and K5:** fixed after M1-18 merges (same files), with the four extra credential stores (CR-17).
- **P2:** fixed now, with a `SessionGate` withdraw call (CR-18).
`env -C` was already settled (it keeps dev's hard deny); it is removed from the open list.

## D-112 — 2026-11-16 — Pedro: Argon reviews M1-24, M1-25 and M1-26
Pedro asked for Gemini 4 Argon `high` to review the three D-111 tasks when they finish, instead of Sonnet. Argon and the Hydrogen authors are both Gemini models, so this is a same-provider review, by the driver's choice. **Withdrawn the same day:** once told that Argon and Hydrogen are both Gemini models, Pedro kept the Sonnet reviews (cross-provider) for all three.

## D-113 — 2026-11-16 — Pedro: M1-23 fix round
After Argon's review (rework: 2 rules-editor blockers, 1 major in the Linux save dialog, 4 minors, 2 nits; `docs/agents/reviews/M1-23-ui-gaps.md`), Pedro chose a fix round ("Yes, fix round"). Same worker model (Claude Opus 5.5, D-109), same branch and worktree, owned paths unchanged. The daemon-side guard for blocker 1 (`CreateRule` refusing shell/runner prefixes) is outside M1-23's paths; it is only noted for a possible CR, not decided.

## D-114 — 2026-11-16 — Pedro: one small M1-18 round
Asked how M1-18 should finish after Argon's round-4 review (two "same as dev" blockers and a slow synthetic glob; `docs/agents/reviews/M1-18-policy-followup-round4.md`), Pedro chose "small m1-18 round" over merging with known limits. Fix round 4 goes to Gemini 4 Hydrogen `high`: relative `..` re-entry globs, propagating the search-variant overflow, the `env -S` off-by-one, and the variant total cap. Argon reviews it (D-101).

## D-115 — 2026-11-16 — Pedro: one more M1-18 round
After Argon's review of fix round 4 (all 20 lines closed, 0 regressions vs dev; two "same as dev" edge cases left and a nit; `docs/agents/reviews/M1-18-policy-followup-round5.md`), Pedro chose "One more round" over merging with known limits (the orchestrator had recommended merging). Fix round 5 goes to Gemini 4 Hydrogen `high`; Argon reviews it.

## D-116 — 2026-11-16 — Pedro: M1-23 round 3, fail-closed rule check
After Argon's review of M1-23 round 2 (rework: the rules editor's refusal misses attached inline code, digit clusters, `deno -q eval`, `bun eval`, `pwsh`, case and APFS lookalikes, and crashes on `constructor`; Inbox `A`/`D` can resolve another thread's approval; `docs/agents/reviews/M1-23-ui-gaps-round2.md`), Pedro chose a fail-closed round 3 over patching the listed spellings: names compared case- and APFS-folded, any option word carrying an inline-code flag letter refused, and prefix allow rules on interpreters and `find` refused unless a script or path is named. Same worker (Claude Opus 5.5). The engine's case-sensitive shell matching (`/bin/BASH -c` payloads aren't read) is outside M1-23; it is noted for a CR.

## D-117 — 2026-11-16 — Pedro: Sonnet reviews M1-18 round 5
Argon's review of M1-18 fix round 5 failed at once: agy reported "Individual quota reached" for Gemini 4 Argon, resetting in about 6.4 days. Pedro chose Claude Sonnet 5.5 to review it instead (cross-provider: Hydrogen wrote the round), over the orchestrator's suggestion of Opus.

## D-118 — 2026-11-16 — Pedro: CR-19, fold shell and wrapper names in the engine
Pedro approved CR-19 (the engine matches shell, wrapper and privilege-tool names case-sensitively; Argon: high for the M1 gate), to be fixed in the post-M1-18 Hydrogen batch with S5, S7, S8, S11, K5 and CR-17, since it touches the same files.

## D-119 — 2026-11-16 — Pedro: the post-M1-18 batch, split
Pedro asked to "break up the hydrogen batch as much as you can without conflicts" and approved the split ("Yes, start four"). Six Gemini 4 Hydrogen `high` tasks, each owning separate functions and line ranges in the policy files, with its own test file:
- M1-27-engine-name-fold (CR-19; review: Opus, security);
- M1-28-ansi-c-words (S7; Sonnet);
- M1-29-cr17-stores (CR-17; Sonnet);
- M1-30-tree-wildcards (S5; Sonnet);
- M1-31-credential-folder-search (S8; Sonnet);
- M1-32-link-globs (S11 + K5; review: Opus, security).
M1-27, M1-30, M1-31 and M1-32 start first (at most 4 Hydrogen jobs, D-104); M1-28 and M1-29 follow as slots free up. Reviews are Claude (cross-provider) while Argon's quota is out (D-117). Merges go one at a time, each checked against the latest `dev`.

## D-120 — 2026-11-16 — Pedro: the task gate is 100%
Pedro: "M1 was supposed to have 14 tasks and it has come to 34 … we should stop overlooking things in the task gates; if it's not 100%, just rework until it gets there." From now on a task merges only when its last review is "approve" with no open findings. Every finding, whatever its severity and including "same as `dev`" gaps in the task's area, is fixed in the same task through rework rounds; a fix that needs other paths widens that task (or joins the running task that owns them), never a new task. Non-converging rounds escalate the model (PLAN §8.3). Only the driver grants exceptions, each recorded here. Written into PLAN §8.4, `docs/agents/README.md` and `CLAUDE.md`. It applies to M1-27 to M1-32, which are running now. The known limits recorded before this decision (K7–K10 and earlier) stay as decided unless the driver reopens them.

## D-121 — 2026-11-16 — Pedro: reopen M1's known limits under the 100% gate
Pedro chose "Reopen them" for the limits recorded before D-120. Each goes into a task of the M1-27 batch that owns (or now owns) its code, never a new task:
- **K5** (`rg -L`'s false block): already in M1-32.
- **K7** (`sh -c '$0'` positional scripts) and **K9** (long `env` lines ask everywhere): M1-27, widened to `shell_c_codes`, `payloads_of` and `expand_unknown_env_cmd`.
- **K8** (a home-wide `**` search asks in Home): M1-30 (its owned range).
- **K10** (slow `*/..` globs): M1-31, widened to the glob normalizer.
- **The M1-23 escalations** (path-scope semantics, `find -exec` and inline code under prefix rules, no daemon-side `CreateRule` guard): M1-29 (queued, not started), widened to the engine's rule matchers and the daemon's `create_rule`; its reviewer becomes Opus (security).
The running tasks (M1-27, M1-30, M1-31) take the added scope in their next round, before their review.

## D-122 — 2026-11-16 — Pedro: fold the open follow-up minors into M1-28
Pedro chose "Yes, fold them in" for the minors and nits still open in the reviews of tasks merged before D-120: M1-22 (login-shell `PATH`, the daemon's piped stderr, two nits), M1-24 (log every error in a batch), M1-25 (a damaged plus open message test), M1-26 (parallel withdrawals under one deadline, tickets leaked by `clear_requests`, a fake-provider `tool_result` test), and a check that M1-21's findings were all addressed. They go into M1-28 (queued, not started), widened to those paths; no new task.

## D-123 — 2026-11-16 — Pedro: workers only write code; one task tests
Seeing the M1-27 batch take 25+ minutes for small fixes (four workers each building the workspace from scratch and running its full test suite at once; load average ~100 on the MacBook Air), Pedro: "the next time … avoid running the worker and test in the same task, make the workers only write code then a single task tests it." From the next dispatch on: workers write code and tests and may run only `cargo fmt` and `cargo check` on their crate; one verification task at a time runs each finished branch's Definition of Done in one shared build folder and records the results; a failure goes back to the worker as a rework round. Written into PLAN §8.4, `docs/agents/README.md` and `CLAUDE.md`. The four workers already running keep their briefs; M1-28 and M1-29, not started, follow D-123.

## D-124 — 2026-11-16 — rodrigo: continue Pedro's plan; reviews go to Codex
**Decided by rodrigo (driver).** rodrigo took the baton and said "run the handoff start and continue, and run the reviews using Codex". The orchestrator continues the `## Next` of log 2026-11-16 #1: the M1-27 batch (D-119, D-121, D-122, under D-120 and D-123), then the Linux-only items.
- **Every review on rodrigo's shifts goes to Codex**: GPT-6.1 Sol (`gpt-6.1-sol`, reasoning `high`), through `codex exec -s read-only` run in the task's worktree. It replaces the Claude reviewers (Sonnet or Opus) named in D-119 and D-121, and Argon. The review is the agent's final message; the orchestrator writes it to `reviews/<id>.md`.
- Codex is OpenAI and the batch's writer is Gemini 4 Hydrogen, so the reviews stay cross-provider. Work written by Claude is reviewed by Codex too, which also keeps it cross-provider.
- **Writers stay as D-084 routes them**: Hydrogen `high`. **D-123 holds**: at most four writers at once on this machine (8 cores, 30 GB; Hydrogen's cap, D-068; D-123's "two" was for Pedro's laptop), and verification runs by the orchestrator, each in the worktree's own target folder (a shared folder mixed builds across worktrees), at most two at a time on this machine; timing failures under that load are re-run alone before they count.

## D-125 — 2026-11-16 — rodrigo: K5 keeps the hard deny
**Decided by rodrigo (driver).** K5 (`rg -L pat`, `--follow`, `grep -R` or `find -L` with no folder named, run from a folder that holds a link into `~/.ssh`) **stays a hard deny in every setting**. It is not changed to Ask.
- **Why:** the M1-32 worker pointed out that the line follows the link and reads the contents of `~/.ssh`, so it is a real credential read. `dev`'s old verdict was Ask/Allow/Allow, which would let Any and FullAccess read private keys. Five tests on `dev` assert the hard deny in all three settings.
- **K5 is closed as correct behaviour.** This is not a known limit, so D-120 needs no exception for it. M1-32's scope is S11 only.
- **Security defaults are unchanged**, since this keeps `dev`'s current behaviour. D-013 gives such changes to Pedro, who can reopen K5.

## D-126 — 2026-11-16 — rodrigo: wait for Hydrogen's quota
rodrigo's Gemini 4 Hydrogen quota ran out at about 19:17 (-03:00), and resets around 20:56. **rodrigo chose to wait** rather than move the writers to Claude (D-047: a worker that hits a limit is paused, not re-routed).
- Paused: M1-32's rework 2 (stopped midway; the orchestrator committed its uncommitted work as WIP, `3b43254`, unchecked), M1-30's rework 3 (didn't start) and M1-29's rework 4 (prompt ready).
- Not paused, because they don't use Hydrogen: the orchestrator's verifications and the Codex reviews.

## D-127 — 2026-11-17 — M1-32 escalates to Opus 5.5 (orchestrator, under PLAN §8.3)
M1-32-link-globs had two Hydrogen `high` fix rounds after the Codex review round 1. Review round 2 (`reviews/M1-32-link-globs-round2.md`) closed round 1's cases but found 3 new blockers and 2 majors in the same area: relocated credential stores, non-UTF-8 names, following archive walkers, unreadable folders and dangling links through file tools. The rounds don't converge, so the model escalates (PLAN §8.3, D-120): **an Opus 5.5 worker** (a Claude subagent) continues on the same branch. It is security work, which D-076 gives to Claude anyway. **The review stays with Codex** (GPT-6.1 Sol, D-124), so it remains cross-provider. rodrigo had said to continue the batch on his own while away. This is the ladder, not a new routing choice; the driver can overturn it.

## D-128 — 2026-11-17 — M1-31 escalates to Opus 5.5 (orchestrator, under PLAN §8.3)
M1-31-credential-folder-search went through four Hydrogen `high` rework rounds. K10's cost bound still fails (`k10_400…`: the work budget doesn't stop the work), and N11's fuzz timing improved but still fails (97 s, against 60 s). The rounds don't converge, so the model escalates: **an Opus 5.5 worker** continues on the same branch. The review stays with Codex. Same reasoning as D-127; the driver can overturn it.

## D-129 — 2026-11-17 — M1-29 escalates to Opus 5.5 (orchestrator, under PLAN §8.3)
M1-29-cr17-stores went through five Hydrogen `high` rounds and two Codex reviews (both rework). Rework 5 then regressed two existing tests in `adversarial_m1_18.rs` (`cr_12_through_links_asks_in_home`, `k2_links_at_any_hop…`). The rounds don't converge, so **an Opus 5.5 worker** continues on the same branch. The review stays with Codex. Same reasoning as D-127 and D-128.

## D-130 — 2026-11-17 — M1-27 escalates to Opus 5.5 (orchestrator, under PLAN §8.3)
M1-27-engine-name-fold went through four Hydrogen `high` rounds. Codex review round 2 (`reviews/M1-27-engine-name-fold-round2.md`) still found 5 blockers, all in K7's positional resolution (`set --`, here-documents, functions and background jobs, unbounded allocation), plus open round-1 items. The rounds don't converge, so **an Opus 5.5 worker** continues, with a fail-closed design: resolve only exact, simple positional cases and Ask for everything else. The review stays with Codex. Same reasoning as D-127 to D-129.

## D-131 — 2026-11-17 — M1-30 escalates to Opus 5.5 (orchestrator, under PLAN §8.3)
M1-30-tree-wildcards went through five Hydrogen `high` rounds. Codex review round 2 (`reviews/M1-30-tree-wildcards-round2.md`) still found 6 majors: round 1's contained-search bypass, unbounded recursion, cubic work and verdict gaps. **An Opus 5.5 worker** continues, with the fail-closed design used for M1-31 and M1-32: one bounded matcher, and Ask whenever a match can't be decided within budget. The review stays with Codex.

## D-132 — 2026-11-18 — M1-28 escalates to Opus 5.5 (orchestrator, under PLAN §8.3)
M1-28-ansi-c-words went through five Hydrogen `high` rounds. Codex review round 2 (`reviews/M1-28-ansi-c-words-round2.md`) still found 4 majors and 2 minors: unreadable ANSI-C words that Allow, `cd` candidates in globbed folders, a withdrawal channel that is never drained, and quadratic markdown. **An Opus 5.5 worker** continues. The review stays with Codex. Same reasoning as D-127 to D-131.

## D-133 — 2026-11-21 — rodrigo: keep `dev`'s behaviour on two findings (orchestrator's pick, at rodrigo's request)
rodrigo asked the orchestrator to choose. It kept `dev`'s behaviour on both:
- **M1-31, review 1, finding 3 (`~/.config`):** a recursive search of `~/.config` **keeps Ask**; it is not hard-denied. This is a recorded exception to S8's "a recursive search of a folder holding a hard-denied credential is hard-denied". Why: searching config files is ordinary work, a hard deny can't be approved, and contract §9 already uses Ask for credential stores outside the hard-deny list (CR-12). The two `policy.rs` tests that expect Ask stay as they are.
- **M1-27, review 2, finding 8 (a long `env` line that can't be read):** **`dev`'s design stays.** Home and a prefix rule ask; Any and FullAccess allow unless a hard deny applies. `adversarial_m1_18`'s "K1 fix2 unbounded safe" row stands. Making unreadable lines ask under FullAccess would change a security default, and D-013 gives that to Pedro.
- Both findings are closed by this decision. Pedro can overturn either one.

## D-134 — 2026-11-21 — rodrigo: Gemini 4 Neon takes Hydrogen's place, and the heavy work
**Decided by rodrigo (driver).** Gemini 4 Neon, through `agy`, takes every role Gemini 4 Hydrogen held on rodrigo's shifts (D-084, D-073, D-074, D-076), and also the heavy tasks: escalations, security fixes, and the work D-127 to D-132 gave to Opus 5.5.
- **Model ids:** `gemini-4-neon-high` for writers, escalations and security; `gemini-4-neon-medium` for utility work. `xhigh` is there for the hardest escalations.
- **The M1-27 batch's six tasks continue on Neon `high`** from their branch tips and handoffs, including the WIP commits left by the Opus workers when the Claude usage limit stopped them.
- **Unchanged:** reviews stay with Codex (GPT-6.1 Sol, `high`, read-only; D-124), so Neon's work is reviewed cross-provider. Writers stay inside the `agy` allowlist (no `python3`, no GUI), and D-123's write-then-verify flow holds. Work that needs path-like literals the policy refuses (D-074) still goes to Claude.
- **`agy` 1.5.14:** the hook check of `HANDOFF.md` passed with Neon in a scratch worktree, which was removed afterwards. `cargo --version` was allowed; the write to `.agents/probe.txt` and `git push` were denied by the hook. `scripts/doctor` names 1.5.14 as the tested version.
- This applies to rodrigo's shifts. Pedro's shifts keep his own routing unless he decides otherwise (D-064).

## D-135 — 2026-11-21 — rodrigo: the policy engine moves to "exact, or not established" (contract rev 4, draft)
**Decided by rodrigo (driver); the security-default changes wait for Pedro (D-013).** The M1-27 batch's 18 Codex reviews were all rework, each finding a neighbouring variant of the last. The cause is in the goals: several must-fix items asked the engine to resolve dynamic shell exactly (K7, K9, `$'…'`, glob-pattern reasoning). rodrigo chose a redesign with variant B:
- Checks are exact where Atrium can read a call completely; everything else is "not established".
- "Not established" asks in Home and under prefix, exact and scoped rules (fail-closed), and allows under Any rules and FullAccess after a best-effort hard-deny check. The contract says so, and so does the UI.
- Variant A (ask for every not-established line under FullAccess too) was rejected: 53% of 3,353 real agent commands on rodrigo's machine use a construct outside the readable grammar, and under FullAccess the hard deny can't stop a deliberate evader anyway (a script file run with `sh x.sh`).
- The draft is `docs/contracts/m1-policy-rev4.md` (CR-20). rodrigo approves its text; Pedro confirms the items marked [D-013] (its §10) before any worker starts on P1–P3.
- **Held:** M1-27, M1-29, M1-30, M1-31 and M1-32 are neither verified nor reviewed further. Their non-policy parts move to M1-33 (from M1-28) and M1-34 (from M1-31), which may go ahead now.

## D-136 — 2026-11-21 — rodrigo: approves the rev 4 contract text, and the go for M1-33 and M1-34
**Decided by rodrigo (driver).**
- **The text of `docs/contracts/m1-policy-rev4.md` (draft 5) is approved.** Five Codex reviews (GPT-6.1 Sol, `high`, read-only) found 21, 15, 5, 1 and then 0 findings; the last one approves (`reviews/rev4-contract-round5.md`).
- **Still open:** Pedro confirms the 14 security-default changes in its §11 (D-013). P0–P5 don't start until he does. CR-20 stays open until then.
- **Go for M1-33-nonpolicy-fixes and M1-34-n9-fixture** (rev 4 §13). The orchestrator extracts the hunks itself (a mechanical copy of files that already passed the batch's reviews for those parts, so no writer); then D-123's verification and a Codex review, under D-120.

## D-137 — 2026-11-22 — rodrigo: go for M1-35-test-flakes (N13, N14, N15)
**Decided by rodrigo (driver).** After M1-33 and M1-34 merged, `dev` is green on Linux except three intermittent tests: N13 (`atrium-app` upgrade signal, under load), N14 (`claude_adapter::questions_use_the_gates_question_ticket`) and N15 (`discover_login_shell_path_handles_noise_failures_and_timeouts`). One task fixes all three: a Neon `high` writer (D-134), the orchestrator's verification with repeated runs (D-123), Codex review (D-124), the 100% gate (D-120).

## D-138 — 2026-11-22 — rodrigo: approves rev 4 §11's 14 items, and the go for rev 4 development
**Decided by rodrigo (driver).** rodrigo approves all 14 items in `docs/contracts/m1-policy-rev4.md` §11 (summary in `rev4-for-pedro.md`) and gives the go for rev 4's tasks P0 to P5.
- **D-013 still holds.** Security defaults are Pedro's call as the owner, so rodrigo's approval counts as the partner's proposal. The work is arranged so that it doesn't need Pedro's word until behaviour changes:
  - **P0, P1 and P2 change no behaviour.** P0 is types, the tool table as data and `limits`; P1 and P2 are built in `policy/v4/` and aren't wired into `SessionGate`. They can merge into `dev` with rodrigo's go.
  - **P3's live parts, P4 and P5 change behaviour.** P3's live parts are daemon rule validation, `Security.tsx` and `rule-form.ts`. They are built and reviewed now, but merge into `dev` only after Pedro confirms §11 (or overturns items, which then go back to the contract).
- **The tool table** (contract §6, P0) is approved like contract text: Codex review, then rodrigo. The rows that change defaults are marked for Pedro.
- **This amends D-135 and D-136,** which held P0 to P5 until Pedro confirmed. CR-20 stays open until Pedro confirms.
- Each task keeps PLAN §8: a brief, Neon `high` writers (D-134), the orchestrator's verification (D-123), Codex review (D-124) and the 100% gate (D-120). Each merge still needs rodrigo's explicit go.

## D-139 — 2026-11-22 — rodrigo: approves rev 4 §11 item 15 (followed-link searches can be Allow in Home)
**Decided by rodrigo (driver).** P0's Codex review (`reviews/M1-36-rev4-p0-interface.md`, finding 2) found that contract §10 row 15 relaxes `dev`'s default but §11 didn't list it.
- **What item 15 says:** `rg -L`, `grep -R`, `find -L` and `ack --follow` are Clear, so Home allows them, when `SessionGate`'s link walk finds no link to a protected path within budget.
- **Unchanged:** a link that reaches a protected path is still a hit (no filter) or Unread (with a filter), and reaching the walk cap is Unread.
- **The documents:** item 15 is added to contract §11 and to `rev4-for-pedro.md`.
- **Under D-013 and D-138,** item 15 goes to Pedro with the other 14. It takes effect only at P5.

## D-140 — 2026-11-22 — rodrigo: P1 and P2 start before P0 merges; the Linux save dialog
**Decided by rodrigo (driver).**
- **P1 (`M1-37-rev4-p1-command-model`) and P2 (`M1-38-rev4-p2-paths`) start now.** Both branch from P0's tip (`1a09705`, review round 4 pending), not from `dev`. They are built in `policy/v4/` behind P0's interface. The types they use (`Word`, `Unit`, the resolver trait) haven't changed since P0's round 2; the churn is in the tool table.
  - If P0's later rounds change those types, P1 and P2 rebase onto P0's final tip.
  - P1 and P2 merge only after P0, and each changes no behaviour, so they need only rodrigo's go (D-138).
  - **P3 waits for P0's approval,** because it builds on the table.
- **M1-23's Linux save dialog** (`app/src-tauri/src/save.rs`, `gtk::FileChooserNative`) **already compiles:** every Linux `cargo test --workspace` since M1-23 builds it. What's still owed is a live check in the running app: Export opens the GTK chooser, Cancel returns, and Save writes a new file. It needs a GUI, so no worker does it; the orchestrator prepares the steps and rodrigo runs them.

## D-141 — 2026-11-22 — rodrigo: P0's tool table shrinks to what the contract needs
**Decided by rodrigo (driver), on the orchestrator's recommendation.** P0's reviews found 18, 6, 6 and 6 findings. From round 2 on, each round fixed one tool's semantics and the next found a neighbouring tool's (sed, tar, patch, codesign, rsync, `git diff --no-index`), the same pattern as the M1-27 batch. The cause is scope: about 120 tools modelled flag by flag.

The table keeps only these row kinds:
1. **Home read-only:** the tools and git subcommands in `HOME_READONLY_COMMANDS`.
   - `AnyExceptForbidden`, mirroring `dev`'s `forbidden_flag` exactly;
   - every word is a candidate path for read and write checks, as on `dev`;
   - a forbidden flag only removes Home eligibility.
2. **Search tools with filters:** `rg` and the `grep` family. These keep:
   - the pattern operand (§11 item 9);
   - the filter dialect and its case rules;
   - recursion and link-following flags (§5, §11 item 15);
   - `dev`'s flag tables.
3. **Wrappers (§4) and nested shells (§4),** in exactly their listed forms.
4. **Code runners (§4):**
   - always Unread, with the inline code or the pinned program file (Unread (program), §11 item 8);
   - an Allow prefix that ends at one is Invalid (§11 item 4).
5. **Conditional runners:** otherwise unknown-tool treatment, but a listed trigger makes the unit Unread:
   - `find -exec`/`-execdir`/`-ok`/`-okdir`;
   - git's program-running forms and `-c`/`--config-env`/`--exec-path`;
   - `sed` scripts with `e`, `w` or `r`;
   - and the like.
6. **Derived-destination writers (§5):**
   - `cp -R`/`-a`, `mv`, `rsync`, `tar -x`, `unzip`, `git clone`, `git checkout`;
   - the writer itself is Unread (§11 item 10);
   - every word is still a candidate path, so a destination hit stands.

**Every other tool leaves the table** and is an unknown tool (§4):
- every word is a candidate path for hard-deny, store and self-protection checks, as on `dev`;
- the unit is a possible writer (§5);
- it is never Home-eligible.

That never allows more than `dev` does, and it removes per-tool semantics as a source of findings. This narrows what the annex lists. The contract text is unchanged: §6 already says a form not in the table is outside the model, and §4 says how an unknown tool is checked.

## D-142 — 2026-11-23 — rodrigo: P2 escalates to Opus 5.5; CR-P2-1 amends P0 before it merges
**Decided by rodrigo (driver), on the orchestrator's recommendation.**

1. **P2 (M1-38) escalates (PLAN §8.3, §8.4).** Its two Neon rework rounds left majors: 14 findings, then 9 (`reviews/M1-38-rev4-p2-paths.md`, `-round2.md`). Round 3 is written by **Opus 5.5**, as a Claude subagent in P2's worktree, with the same brief, the handoff and both reviews. Codex GPT-6.1 Sol stays the reviewer, from another provider.
2. **CR-P2-1 is accepted.** P0's `ProtectedSet` (`policy/model.rs`) gains `write_only_hard_deny_identities`: the identities of existing write-only protected files (`~/.ssh/config`, `~/.ssh/authorized_keys`, Atrium's protected paths and their members), each with its hard-deny id, checked only when the target's access is not Read (contract §5). Without it a standalone `check_target` with Write access through a hard link returns Clear, and Codex confirmed the gap is real under the frozen interface.
   - P0 (M1-36) gets a short amendment round (the field, its docs, the stubs and tests that build a `ProtectedSet`), then a Codex review, before P0 merges.
   - P1 and P2 are rebased onto P0's amended tip.
   - P0's merge still needs rodrigo's go (D-138).

## D-143 — 2026-11-23 — rodrigo: P1 escalates to Opus 5.5
**Decided by rodrigo (driver), on the orchestrator's recommendation.** P1 (M1-37) had two Neon rework rounds, and its reviews found 9, then 6, then 3 findings (`reviews/M1-37-rev4-p1-command-model.md`, `-round2.md`, `-round3.md`). The 3 left are majors and all one class, §8 budgets: work or allocation done before it is charged. Under PLAN §8.3 and §8.4, round 5 is written by **Opus 5.5**, as a Claude subagent in P1's worktree, with the same brief, the handoff and the three reviews. It must audit the whole class, so every scan, copy and allocation is charged before it happens. Codex GPT-6.1 Sol stays the reviewer.

## D-144 — 2026-11-23 — rodrigo: CR-P2-2 amends P0 again (identity gaps)
**Decided by rodrigo (driver), on the orchestrator's recommendation.** P2's round 3 (Opus 5.5, D-142) filed change request CR-P2-2, and the driver accepted it. When the protected-set builder's identity collection stops early (a walk cap of 4,096 entries or 16 levels, an unreadable folder, a filesystem cap), a target the gap can affect must be Unread, never Clear (§2, §5). The frozen `ProtectedSet` can't carry that, so the pure `check_target` and the checks inside a recursive walk can't see it. Two cases fail until the field exists.
- **P0 (M1-36) round 7** adds `ProtectedSet::identity_gaps: Vec<IdentityGap>` to `policy/model.rs`. It also moves in `IdentityGap { reason, scope, write_only }` and `GapScope { HardLinks, Through(FileIdentity), AnyTarget }` as P2 defined them. A Codex review and the verification follow.
- **P2** then drops its `ProtectedSetBuild` workaround and applies the gaps inside `check_target`. P1 is rebased onto the new tip.
- P0's merge still needs rodrigo's go (D-138).

## D-145 — 2026-11-23 — rodrigo: P2's protected-set builder promises what `dev` does, no more
**Decided by rodrigo (driver), on the orchestrator's recommendation.** P2's round 4 (Opus 5.5) closed review 3's "incomplete collection" findings by making every builder gap `AnyTarget`. Any protected tree past the builder's walk caps (4,096 entries or 16 levels) or with an unreadable folder would then make every target that is not a hit Unread. A large Chrome profile, gcloud logs, `~/.zsh_sessions` or a growing Atrium data folder would trigger it, so Home and prefix rules would ask nearly always. Like D-141, the fix is to narrow what the builder promises.

**The ruling (contract §5, read with §1 step 4):**
1. **Protected trees are protected by name and by the identities of their roots.** The name means every listed-fold spelling (§5). The roots are the tree root and its existing ancestors, compared with a target's path and existing ancestors. That is where hits come from, as on `dev`.
2. **Members' identities are collected for hard links, within the builder's walk caps.** A cutoff in that collection is Clear, as in §5's bounded hard-link walk. A multiply-linked target is already Ask in every setting (§1 step 4), so a hard-linked alias of an uncollected member still asks. A hard-linked alias of a collected member is a hit.
3. **Symlink targets are recorded only for `~/.ssh` members, as on `dev`.** A direct read of the external target of a symlink inside another protected tree is not a hit and not Unread, the same as `dev`. Reading it through the protected spelling stays a hit by name and by the identity of the folder that holds the link.
4. **A gap is Unread only where the builder cannot establish a root or its name:**
   - a protected root or `~/.ssh` that can't be listed or stat'ed within the filesystem caps;
   - an unreadable folder on the path to a root.

   Its scope is the targets that root could cover (`Through(root)`, or `AnyTarget` for `~/.ssh` and for a root whose identity is unknown).
5. **This never allows more than `dev`.** It removes the open-ended "every possible member" promise that kept producing neighbouring findings. Every other §5 rule stands: walking linked directories, fold discovery from `/`, budgets, TooLarge above Exhausted, and CR-P2-1's write-only identities.

P2's next round, round 5 (Opus 5.5, D-142), applies this ruling, keeps the rest of round 4, and fixes the tests to match. The reviewer reviews against this ruling.

## D-146 — 2026-11-24 — rodrigo: §3's bracket class is a closed form; P1 gets one more Opus round
**Decided by rodrigo (driver), on the orchestrator's recommendation.** P1's (M1-37) reviews found 9, 6, 3, 2 and 2 findings. The last two came after Opus's two rounds (D-143), which under PLAN §8.4 would escalate again. They are lexer edge cases, not a class (`reviews/M1-37-rev4-p1-command-model-round5.md`).
1. **§3's `[…]`, clarified as a closed form.** An unquoted bracket class within the model has non-empty members. Each member is an allowed unquoted character (§3), a range `a-z` between two such characters, or a quoted or escaped byte. There is no `!` or `^`, as §3 already says.
   - These forms are outside the model, so the unit is Unread: `]` as the first member, `[` as a member, and POSIX named classes `[:…:]`, `[=…=]` and `[.….]`.
   - This only adds Unread (more asks, never a missed hit). Review 5's finding 2 (`[]A]`, `[A[]`, `[[:upper:]]`) is closed by this ruling. The test at `lex/tests.rs:192` stays as it is.
   - P2's glob expansion (§5) applies to classes within this form only.
2. **An exception to PLAN §8.4: Opus 5.5 writes one more P1 round.** Review 5's finding 1 is a real bug: an empty heredoc delimiter (`cat <<''`) turned heredoc data into exact units. §3 already puts here-documents outside the model. Opus fixes it, applies point 1 with tests, and the round is reviewed as usual. If that review still has findings, the orchestrator brings them back to the driver before any further round.

## D-147 — 2026-11-24 — rodrigo: one more Opus round for P2
**Decided by rodrigo (driver), on the orchestrator's recommendation.** P2 (M1-38) has had three Opus rounds (D-142, D-145). Its reviews found 14, 9, 8 and 7 findings (`reviews/M1-38-rev4-p2-paths-round4.md`). The two most serious of review 4's findings share one cause, a regression against `dev`. P2 compares protected names only on the canonical path. `dev` also compares them on the written spelling: `Sensitive::hit` runs over `all_paths`, which includes the lexical resolution. So `~/.config/google-chrome/Cookies` or `~/.azure/msal_token_cache.json` stops being a hit when the root or file is a symlink. The other findings are local.

**An exception to PLAN §8.4:** Opus 5.5 writes one more P2 round and fixes all seven findings. Protected names, in every listed-fold spelling, are checked on both the written (lexically normalised) spelling and the canonical path, as on `dev`. D-145 still bounds what the builder promises. If the next review still has findings, the orchestrator brings them back to the driver before any further round.

## D-148 — 2026-11-24 — rodrigo: a short Opus round for P1; D-146's two stricter bracket rules confirmed
**Decided by rodrigo (driver), on the orchestrator's recommendation.**
1. **P1's last finding.** Review 6 of P1 (M1-37, `reviews/M1-37-rev4-p1-command-model-round6.md`) found one major. If the budget runs out right after the 513th unit has been read completely, both lexers return Exhausted (Ask) instead of TooLarge (Deny), against §1's precedence and §8's structural cap. **Exception to PLAN §8.4:** Opus 5.5 fixes only that, in both lexers, with combined cap-and-exhaustion tests. If the next review still has findings, they come back to the driver.
2. **D-146 is amended with two rules.** Both only add Unread.
   - Unquoted `/` is not an accepted member of `[…]`. A slash never matches inside a class in pathname matching, and the shells treat it differently.
   - A quoted or escaped `!` or `^` inside a class is also outside the model, following D-146's unqualified "no `!` or `^`".

## D-149 — 2026-11-24 — rodrigo: CR-P2-3 amends P0 (the written spelling on `Target`)
**Decided by rodrigo (driver), on the orchestrator's recommendation.** D-147 makes P2 check protected names on the written spelling as well as the canonical path, as `dev` does. The frozen `check_target(target, …)` and `check_recursive_root(root, …)` receive only a `Target`, and its resolution carries the canonical path, so these standalone entry points can't see the written spelling. Two cases fail. One is `~/.config/google-chrome/Cookies` when the folder is a link.
- **P0 (M1-36) round 8** adds `written: Option<Vec<u8>>` to `Target` in `policy/model.rs`: the lexically normalised written spelling, which `resolve_literal` and glob expansion fill.
- A Codex review and the verification follow. P1 and P2 are rebased onto the new tip.
- P2 then replaces its side channel (`push_checked_written`, `written_root`) with the field.
- P0 has not merged yet, so `dev` is untouched. Its merge still needs rodrigo's go (D-138).

## D-150 — 2026-11-24 — rodrigo: one more short Opus round for P1 (structural caps before charges)
**Decided by rodrigo (driver).** P1's review 7 (`reviews/M1-37-rev4-p1-command-model-round7.md`) closed round 6's finding and found one more in the same family. In the best-effort pass, a line over `MAX_BYTES` with a zero budget is Exhausted (Ask) instead of TooLarge (Deny), because the entry charge comes before the size check.

**Exception to PLAN §8.4:** Opus 5.5 reorders both best-effort entry points. It also audits the whole "TooLarge beats Exhausted" rule: every structural cap is checked before any fallible charge, in every P1 entry point. If the next review still has findings, they come back to the driver.

## D-151 — 2026-11-24 — rodrigo: one more Opus round for P2; P3 and P4 start now
**Decided by rodrigo (driver), on the orchestrator's recommendation.**
1. **P2 (M1-38).** Review 5 closed review 4's seven findings and found six narrower ones (`reviews/M1-38-rev4-p2-paths-round5.md`). The two high ones are a recursive Unread root that skips its written name, and `rg -L` through a link to a linked browser root, which `dev` denies. **Exception to PLAN §8.4:** Opus 5.5 writes one more round. It adopts `Target::written` (CR-P2-3, D-149) after a rebase onto P0's round-8 tip `a5b9b3b`, and fixes the six findings. If the next review still has findings, they come back to the driver.
2. **P3 and P4 start now** from P0's approved tip `a5b9b3b`, the same way P1 and P2 did (D-140), under D-138's go for P0–P5.
   - The orchestrator writes their briefs from the contract and dispatches Neon writers.
   - They rebase if P0 changes again.
   - Behaviour-changing merges (P3's live parts, P4, P5) still wait for Pedro's confirmation of the §11 items (D-138, D-013).

## D-152 — 2026-11-24 — rodrigo: P0 and P1 merge into `dev`; one more Opus round for P2
**Decided by rodrigo (driver).**
1. **P0 (M1-36) and P1 (M1-37) merge into `dev`, P0 first.**
   - Codex approved both with no findings: P0 in rounds 5–8 (`reviews/M1-36-rev4-p0-interface-round8.md`), P1 in round 8 (`reviews/M1-37-rev4-p1-command-model-round8.md`).
   - Both are green in the orchestrator's verification: fmt, clippy, workspace rc=0 and three core runs. P0 is at `a5b9b3b`, P1 at `d2c1636`.
   - Neither changes behaviour: nothing is wired into `SessionGate` (D-138). The merge stays local, and the push happens at handoff (D-005).
   - P2, P3 and P4 rebase onto `dev` from now on. A later P0 change request becomes a small task on `dev`.
2. **P2 (M1-38).** Review 6 (`reviews/M1-38-rev4-p2-paths-round6.md`) closed round 5's findings and both CR-P2-3 cases, and accepted the pure `check_target` alias limit. It found five new findings, two of them high, mostly in the alias code round 7 ported from `dev`. **Exception to PLAN §8.4:** Opus 5.5 writes one more round and sweeps two classes: a hit is kept before any fallible check, and every filesystem error in the checking phase is Unread. If the next review still has findings, they come back to the driver.

## D-153 — 2026-11-24 — orchestrator (PLAN §8.4): P3's owned paths widen for CR-P3-1 to CR-P3-3
**Decided by the orchestrator under PLAN §8.4** ("if a fix needs paths outside the task's owned paths, the orchestrator widens that task's owned paths, unless another running task owns them"). P3's (M1-39) first review (`reviews/M1-39-rev4-p3-tools-rules.md`, 14 findings) found that the workarounds for three of P3's change requests leave defects:
- **CR-P3-1:** the daemon mirrors the §7 validator, and the mirror already diverges from core.
- **CR-P3-2:** Settings never shows stored invalid rules.
- **CR-P3-3:** rule coverage can't see P1's and P2's unit-level Unread, so a prefix Allow can suppress a Deny.

P0 is merged (D-152), and no running task owns those files. So P3's round 2 may also edit:
- `crates/atrium-core/src/policy/mod.rs`: a public validation entry point;
- `crates/atrium-core/src/policy/model.rs`, only to add per-unit outcomes to `RuleEvalContext`;
- the `Rule` listing in `atrium-protocol`, its TypeScript mirror, and the Settings rules list that renders invalid rules.

Each change is additive and keeps every existing field. P2 doesn't use `RuleEvalContext`. CR-P3-4 is not a defect. P4's first review has one low finding (jargon in the Settings text), which goes back to P4.

## D-154 — 2026-11-24 — rodrigo: P2's alias rules are a literal port of `dev`'s
**Decided by rodrigo (driver), on the orchestrator's recommendation.** P2's (M1-38) review 7 (`reviews/M1-38-rev4-p2-paths-round7.md`) closed round 6's findings and found four more, all in the protected-root alias code that round 7 rebuilt from `dev`'s idea. The review counts went 7, 6, 5, 4. The two high findings are differences from `dev`:
- `dev`'s `alias_fix` compares ancestor **identities**, so it catches a protected root reached under another name, such as a bind mount. P2 compares canonical spellings.
- Filter probes ignore alias spellings.

**Exception to PLAN §8.4:** Opus 5.5 writes one more P2 round. It **ports `dev`'s `alias_fix` and `links_below` (`deny.rs`/`engine.rs`) as literally as P2's types allow**, by ancestor identity, with budgets charged. It doesn't reinvent them.
- Probes run on every applicable spelling: canonical, written and alias.
- It also fixes review 7's other two findings.
- If the next review still has findings, they come back to the driver.

## D-155 — 2026-11-24 — rodrigo: P2 keeps its Opus rounds while findings fall
**Decided by rodrigo (driver), on the orchestrator's recommendation.** P2's (M1-38) review counts fell one per round after D-145: 7, 6, 5, 4, 3 (`reviews/M1-38-rev4-p2-paths-round8.md`). Each round's findings are narrower than the last.

**Standing exception to PLAN §8.4 for P2 only:** Opus 5.5 keeps writing P2's rounds, without coming back to the driver each time, while three conditions hold:
- each review finds fewer findings than the one before;
- no review finds a blocker;
- no change request against the interface appears.

If the count stalls or rises, a blocker appears, or an interface change is requested, the orchestrator brings it to the driver. Failing tests found by the verification go into the same round.

## D-156 — 2026-11-24 — rodrigo: trigger detection never consumes option values; P3 escalates to Opus 5.5
**Decided by rodrigo (driver), on the orchestrator's recommendation.** P3's (M1-39) reviews found 14, 2 and then 3 findings, so the count rose (`reviews/M1-39-rev4-p3-tools-rules-round3.md`). All three new findings come from round 3's sweep, which started modelling how many values each option consumes:
- GNU `tar -s` is boolean, so treating it as taking a value swallowed `-x`;
- `git diff --unified` takes an optional value, so treating it as taking one swallowed `--ext-diff`;
- `gawk -Wsource=` supplies code.

D-141 removed flag arities from these rows precisely to avoid this.

**The ruling (§6, D-141):**
- When P3 looks for triggers, code and pinned programs, **no word is consumed as an option's value**.
- Any word that could be a trigger under some reading makes the unit Unread. So does any letter of a short-option cluster that could be one, or any form that could supply code (`-e`, `-f`, `-W…`, `--source`, …).
- Over-approximating is accepted. It only adds Unread, so more asks and never a missed hit. Round 2's `git -Csrc` finding is therefore closed by this ruling: a `c` in a cluster may fire.
- Arities stay only where the frozen table lists them: the Search rows' flag tables, `dev`'s forbidden flags, and the §4 wrappers.

**Escalation (PLAN §8.3, §8.4):** P3 had two Neon rework rounds and still has majors. Round 4 is written by **Opus 5.5**, as a Claude subagent in P3's worktree. It removes the arity modelling outside the table, applies this ruling in core and in the app's validator together, and fixes review 3's three findings. Codex GPT-6.1 Sol stays the reviewer.

## D-157 — 2026-11-24 — Pedro: confirms all 15 items of rev 4 §11
**Decided by Pedro (driver, owner; D-013).** Pedro confirms every item in `docs/contracts/m1-policy-rev4.md` §11, items 1 to 15 (summary in `rev4-for-pedro.md`). Rodrigo's approval in D-138 and D-139 was the partner's proposal; this confirmation makes them the security defaults.
- **This includes** item 1 (Unread allows under Any rules and FullAccess after the best-effort pass), item 15 (followed-link searches can be Allow in Home when the link walk finds nothing protected), and the later rulings that narrow or extend the contract within those items: D-141, D-145, D-146, D-147, D-148 and D-156. Each of them only adds Unread or matches `dev`.
- **CR-20 is closed** (approved).
- **What it unblocks:** P4 (M1-40), P3's live parts (M1-39: daemon rule validation, `rule-form.ts`, rule validity in Settings) and P5 (M1-41) may merge into `dev` once each one passes its own gate (D-120). **Each merge still needs the driver's explicit go.** This decision doesn't approve any merge by itself.

## D-158 — 2026-11-24 — Pedro: Gemini 4 Neon takes the heavy work on Pedro's shifts too
**Decided by Pedro (driver).** D-134's routing now applies to Pedro's shifts as well, replacing his Hydrogen routing (D-064). Gemini 4 Neon through `agy` takes the heavy tasks: writers, escalations and security fixes.
- **Model ids:** `gemini-4-neon-high` for writers, escalations and security; `gemini-4-neon-xhigh` for the hardest escalations; `gemini-4-neon-medium` for utility work.
- **Unchanged:**
  - Reviews stay cross-provider: Codex (GPT-6.1 Sol, `high`, read-only; D-124) for Neon's work.
  - D-123 (workers only write) and D-120 (the 100% gate).
  - Work that needs path-like literals the `agy` policy refuses (D-074) still goes to Claude.
  - Rounds already running with Opus (P2 under D-155, P3 under D-156) stay with Opus.
- **Before the first Neon run on Pedro's Mac:** `agy` here is 1.5.15, and `scripts/doctor` has only tested 1.5.14. Repeat D-134's hook check (an allowed `cargo --version`, a denied write to `.agents/` and a denied `git push`) in a scratch worktree first.

## D-159 — 2026-11-24 — Pedro: merge P4 (M1-40) into `dev`
**Decided by Pedro (driver).** P4 (`agent/neon/M1-40-rev4-p4-ui-ledger` @ `33b60ff`) is merged into `dev` as `c8a73590`. It was approved in Codex review round 2 with no open findings (D-120), and §11 is confirmed (D-157).
- **No rebase was needed.** `dev` had moved only in `docs/` since the branch's base `0819536e`, and `git merge-tree` was clean.
- **The orchestrator's single verification on the merged tree, on macOS (D-123):** fmt and workspace clippy clean; `check-protocol-ts` up to date; **886 passed, 0 failed, 7 ignored**; app typecheck clean, **377 vitest** passed, build OK.

## D-160 — 2026-11-24 — Pedro: agent environment awareness and a welcome flow (CR-21, PLAN §3.22)
**Decided by Pedro (driver, owner),** agreed with the orchestrator on 2026-11-16 and written into the plan now. This adds PLAN §3.22 and an M2 item:
- **An environment brief for agents.** It is built from live state, names blocked things by category, informs and never grants, and comes in kinds by role (Home or orchestrator, workspace, delegated, reviewer).
- **Three levels:**
  1. off;
  2. MCP only (`atrium://environment` resource, `atrium_environment` tool), which is the recommended default;
  3. MCP plus **opt-in prompt injection**, the only exception to §3.2's "we never rewrite prompts". It shows a preview with a token count, can be overridden per workspace, marks the threads it was injected into, and refreshes when the policy changes mid-session.
- **A compaction spike first:** how each provider compacts, whether the injection channel survives, and what signal the adapter sees. Its results drive the brief's re-injection and a new `ContextCompacted` event with a marker in the thread.
- **A first-launch welcome flow:** providers found (with §3.18's import offer folded in), security preset, brief level, and opt-in heavy features (all off). It is skippable and never blocks first use.
- **Milestone: M2**, after the M1 gate. Nothing starts until the driver gives a go for that phase.

## D-161 — 2026-11-24 — Pedro: P2's and P3's next writer rounds go to Neon
**Decided by Pedro (driver).** This replaces the Opus 5.5 writer in D-155 (P2) and D-156 (P3). The Opus sessions for those rounds live on rodrigo's machine. The orchestrator picked the effort: **`gemini-4-neon-xhigh`**, because both tasks are escalations past two Neon `high` rounds (D-158).
- **P2 (M1-38):** round 10 (`cae98db`, written by Opus) is verified first (D-123), then gets Codex review 9. Any further round is written by Neon `xhigh` on the same branch. D-155's rules still hold: rounds go on while each review finds fewer findings, and the task goes back to the driver if the count stalls or rises, a blocker appears, or an interface change is requested.
- **P3 (M1-39):** round 4 is written by Neon `xhigh` from `b021ad4`. It follows D-156's ruling (trigger and code detection never consumes option values), removes the arity modelling outside the frozen table in core and in `app/src/chat/rule-form.ts` together, and fixes review 3's three findings.
- **Unchanged:** reviews by Codex (GPT-6.1 Sol, `high`, read-only); D-123's write-then-verify flow; D-120's 100% gate. Work that needs path-like literals the `agy` policy refuses (D-074) goes back to Claude.
- **First:** the `agy` 1.5.15 hook check (D-158).

## D-162 — 2026-11-24 — Pedro: Sonnet 5.5 reviews P2 and P3 while Codex is out
**Decided by Pedro (driver).** Codex has no usage left on Pedro's account; on its ChatGPT login it refuses `gpt-6.1-sol`, `gpt-6.1`, `gpt-6-astra` and `gpt-6`. So **Claude Sonnet 5.5** replaces Codex (D-124) as the reviewer for P2 (M1-38) and P3 (M1-39) on Pedro's shifts. It runs as a read-only Claude subagent in the task's worktree, with the same review prompt and the same D-120 rules.
- **Cross-provider:** Sonnet (Anthropic) reviewing Neon (Google). P2's round 10 was written by Opus, but review 9 is followed by Neon's round 11, and every later round is reviewed again.
- **Codex goes back to reviewing** when the usage returns, or on rodrigo's shifts.

## D-163 — 2026-11-24 — Pedro: go for M1-42-n16-bridge-test-race
**Decided by Pedro (driver).** M1-42 starts now, following its brief: a Neon `medium` writer (D-158), the orchestrator's verification (D-123), a Sonnet 5.5 review (D-162) and the 100% gate (D-120).
- **Three writers at once:** it runs alongside P2's round 11 and P3's round 4, one more than D-123's guideline of two on a laptop.
  - It is a test-only change, and its worker runs only `cargo check -p atrium-app --tests`.
  - Its builds use the shared build folder (`CARGO_TARGET_DIR` set to the main checkout's `target/`), so it adds no second cold build on disk.

## D-164 — 2026-11-24 — Pedro: delete the old worker branches; superseded ones kept as tags
**Decided by Pedro (driver).** The orchestrator did the deletion.
- **Merged into `dev`, deleted on `origin` and locally:**
  - `agent/sonnet/M1-13-adversarial`;
  - `agent/hydrogen/M1-16-requests-and-notifications`;
  - `agent/hydrogen/M1-20-gate-audit`, which was local only. Its handoff was first copied to `docs/agents/handoffs/M1-20-gate-audit.md`, because it existed only on that branch.
- **Superseded by rev 4 (D-135), and never merged:** `agent/hydrogen/M1-27-engine-name-fold`, `M1-28-ansi-c-words`, `M1-29-cr17-stores`, `M1-30-tree-wildcards`, `M1-31-credential-folder-search` and `M1-32-link-globs`.
  - Before deleting, each `origin` tip was tagged `archive/<task>` and the tags were pushed. The rev 4 briefs' disposition lists, and P5, still read hunks and tests from them.
  - The branches were deleted on `origin` and locally.
- **Kept:** `agent/orchestrator/M1-33…`, `M1-34…` and `agent/neon/M1-35…` to `M1-37…`, `M1-40…` (merged, rodrigo's choice to keep), plus every branch still in flight.

## D-165 — 2026-11-24 — Pedro: merge P3 (M1-39) into `dev`
**Decided by Pedro (driver).** P3 (`agent/neon/M1-39-rev4-p3-tools-rules` @ `bbe928de`) is merged into `dev` as `b48e9324`.
- **Review:** approved in Sonnet review round 5 with no findings (D-120, D-162; `reviews/M1-39-rev4-p3-tools-rules-round5.md`). The optional fixture rows it mentions are not findings.
- **No rebase was needed.** `dev` had moved only in `docs/` since the branch merged `dev` in (`27a11d1c`, after P4), and `git merge-tree` was clean.
- **The orchestrator's single verification of round 5, on macOS, in the worktree's own `target/` (D-123):** fmt and workspace clippy clean; `check-protocol-ts` up to date; **925 passed, 0 failed, 7 ignored**; app typecheck clean; **373 vitest** passed.
- **Linux is owed for the M1 gate.** P3 is not wired into `SessionGate`; P5 (M1-41) does that.

## D-166 — 2026-11-24 — Pedro: open and start M1-43 (N17)
**Decided by Pedro (driver).** N17, the `atrium-host` `supervise.rs` `kill_recorded_returns_verified_when_gone_leader_group_drains_within_timeout` flake under load, gets its own task: M1-43-n17-supervise-drain-flake (`briefs/M1-43-n17-supervise-drain-flake.md`). Neon `medium` writes it, and Sonnet 5.5 reviews it (D-158, D-162).
- **What M1-43 must do:** find the cause first, then make the test deterministic. It must not raise `GROUP_DRAIN_TIMEOUT`, loosen the assertion or add retries. Product code changes only if the code itself is wrong.

## D-167 — 2026-11-24 — Pedro: brief M1-44 (N18), start later
**Decided by Pedro (driver).** N18, the `atrium-agents` `M1-28-followups.rs` `claude_delivered_question_blocked_withdrawals_stay_bounded_and_complete` flake under load, gets its own task: M1-44-n18-delivered-question-withdraw-flake (`briefs/M1-44-n18-delivered-question-withdraw-flake.md`). Neon `medium` writes it, and Sonnet 5.5 reviews it.
- **The brief is approved, but the task isn't started.** It starts with a separate go from the driver once the agy quota is back. (On 2026-11-24 the quota ran out during P2 round 13, with a reset in about 3 h.)
- **Possible product bug:** if `QuestionAsked` reaches the session before its ledger record is written, that is a product ordering bug, and M1-44 fixes it in the product.

## D-168 — 2026-11-24 — Pedro: merge M1-42 (N16) into `dev`
**Decided by Pedro (driver).** M1-42 (`agent/neon/M1-42-n16-bridge-test-race` @ `1e59e5eb`) is merged into `dev` as `6281107a`. It was approved in Sonnet review round 4 with no findings (D-120, D-162; `reviews/M1-42-n16-bridge-test-race-round4.md`) after 5 rounds.
- **What changed:** only the bridge tests' fake daemon (`mod tests` in `app/src-tauri/src/bridge.rs`) and the handoff.
  - It now answers `SubscribeInbox` and registers the connection under one lock, like `Hub::subscribe_inbox`.
  - It counts live and answered subscriptions, and every pushing test waits for its subscription.
- **No rebase was needed.** The orchestrator's round 5 verification ran on the branch merged into `dev` with P3 (`82f8d115`), and `dev` has changed only in `docs/` since. It was clean on macOS: fmt and workspace clippy clean; `bridge::` ×300 with 0 failures. The workspace had one failure, N18, unrelated and routed to M1-44.
- **N16 is closed.**


## D-169 — 2026-11-24 — Pedro: Claude reviews run inside agy
**Decided by Pedro (driver).** The orchestrator's own Claude usage is nearly spent. agy's Claude models (`claude-sonnet-5-5-{low,medium,high}`, `claude-opus-5-5-{low,medium,high}`) draw on a separate limit from agy's Gemini models.
- **What changes:** from now on, the Sonnet 5.5 reviews (D-162) run as agy workers (`scripts/agent-run agy claude-sonnet-5-5-high <task> <prompt>`), not as Claude Code subagents.
  - Each review runs in the task's worktree, with `AGENT_RUN_LOG=<task>-review<N>` so the worker's logs aren't overwritten.
  - The prompt makes the reviewer read-only, and its final message is the review. The agy policy hook still applies.
- **Tooling:** `scripts/agent-run` gains the optional `AGENT_RUN_LOG`.

## D-170 — 2026-11-24 — Pedro: start M1-44 when Neon's quota is back; review fallback
**Decided by Pedro (driver).**
- **M1-44 (N18) has its go.** It starts together with P2 round 13 and M1-43 round 2, when the agy Gemini quota resets (about 02:03). That replaces D-167's "start later".
- **Review fallback.** If agy's Claude (Sonnet) usage runs out, the Sonnet reviews (D-162, D-169) run on Pedro's Claude plan as read-only Claude Code subagents (`model: sonnet`), as they did before D-169.

## D-171 — 2026-11-25 — Pedro: merge M1-43 (N17) into `dev`
**Decided by Pedro (driver).** M1-43-n17-supervise-drain-flake is merged into `dev` as `6834b3c7`, after Sonnet's review 3 approved with no findings (`reviews/M1-43-n17-supervise-drain-flake-round3.md`). N17 is closed.
- **The fix is test-only.** The gone-leader drain test's member joins the leader's group as the test's own child, is reaped by the test, and is released by an explicit message. That removes the PID 1 reap, the macOS CLOEXEC EOF window and the heavyweight test-binary member. `GROUP_DRAIN_TIMEOUT` and `src/supervise.rs` are unchanged.
- **Verification (macOS):** workspace 932/0/7; `supervise` ×200 quiet and ×100 under load (up to 72) with 0 failures. Round 2's 2 uncaptured failures under load drove round 3.
- **Known, out of scope:** five other `supervise` tests still depend on init reaping within 2 s (listed in the M1-43 handoff §3). A failure there is not an N17 regression.

## D-172 — 2026-11-25 — Pedro: merge M1-44 (N18) into `dev`; sign off its `Cargo.toml` deviation
**Decided by Pedro (driver).** M1-44-n18-delivered-question-withdraw-flake is merged into `dev` as `482da38b`, after Sonnet's review 4 approved with no findings (`reviews/M1-44-n18-delivered-question-withdraw-flake-round4.md`). N18 is closed.
- **Cause:** not a product ordering bug. The test's 150 ms `gate_deadline` also bounded real SQLite question tickets, so under load a late ticket was denied without `QuestionAsked` and its row stayed pending behind the test's blocked withdraw. In production the late row is always withdrawn (`OrphanGuard`) and never reaches the UI (`event_opened = 0`).
- **Fix:** a `#[doc(hidden)]` `ClaudeAdapter::with_withdraw_timeout` seam (production default unchanged), deterministic paused-clock tests, and three Claude tests keeping the default `gate_deadline`.
- **Deviation signed off:** `crates/atrium-agents/Cargo.toml` gains `tokio` with `test-util` under `[dev-dependencies]` only, for the paused-clock tests. It is outside the brief's owned paths; `Cargo.lock` is unchanged.
- **Change request logged** (`m1-must-fix.md`, CR-M1-44): move the override into `ClaudeOptions::withdraw_timeout`, matching `CodexOptions`, the next time `ClaudeOptions` may change, and drop the hidden method.

## D-173 — 2026-11-25 — Pedro: P2 round 15 on Neon xhigh after the D-155 rise
**Decided by Pedro (driver).** P2's review counts went 1 (review 10), 1 (review 11, a stall the orchestrator should have brought to the driver then), 2 (review 12, a rise). Under D-155 that comes to the driver. Pedro keeps Neon `xhigh` writing P2: round 15 fixes review 12's two Lows (the macOS `st_blksize` stream charge, and the name copy before its compute charge) and its test gaps. Reviews run on Pedro's Claude plan (D-170), since agy's Claude models hit their weekly limit on 2026-11-25 (reset in about 6.7 days). D-155's conditions still apply to later rounds.


## D-174 — 2026-11-25 — Pedro: merge P2 (M1-38) into dev
**Decided by Pedro (driver).** P2 (`agent/neon/M1-38-rev4-p2-paths` at `2c304075`) passed Sonnet review 13 with no findings (D-120 gate met). Merged into `dev` as `5e13aa19`. The merged tree passes the full DoD on macOS: workspace 1049/0/7, fmt, clippy, protocol, typecheck and 373 vitest. The first run failed one `atrium-host` `supervise` test that P2 doesn't touch. That test then passed 300 of 300 runs and the workspace rerun was clean. It is logged as N19. A Linux run of P2 is still owed (rodrigo). P5 (M1-41) is next and needs the driver's go.

## D-175 — 2026-11-25 — Pedro: start P5 (M1-41)
**Decided by Pedro (driver).** Both of P5's prerequisites are merged: P2 (D-174) and P3 (D-165). P5 starts on Neon `xhigh` (D-158, D-161), on `agent/neon/M1-41-rev4-p5-integration`, cut from `dev` at `5c4d154f`. Its review runs on Pedro's Claude plan with Sonnet 5.5 (D-162, D-170), while agy's Claude models are at their weekly limit. The integrated rev 4 review (§13 step 5) is still the driver's pick. D-155's conditions apply to P5's rework rounds.

## D-176 — 2026-11-25 — Pedro: P5's rework on Opus 5.5, and the contract answers from review 1
**Decided by Pedro (driver).** P5's review 1 asked for changes (12 findings, 52 failing tests). Pedro decided:
1. **Writer:** Neon's usage is used up, so the rework is written by **Opus 5.5 as a Claude Code subagent on Pedro's plan**, in P5's worktree, under the same worker rules (D-123: only `cargo fmt --all` and `cargo check --workspace --tests`; never push, merge, rebase or switch branches). The review stays on Sonnet 5.5 (D-162, D-170).
2. **§3 amended (§11 item 16):**
   - a `~` inside a word is literal, except right after a `=` or a `:`, where shells may expand it;
   - `>&m`/`>&-` without `n` are the same as `1>&m`/`1>&-`, with `m` in 0–2.

   The orchestrator narrowed the `=`/`:` exception and the digit-only `m`, so the amendment doesn't admit a real tilde expansion or a `>&file` redirect. This means P1's lexer changes in P5.
3. **A folder linked from inside a protected tree is protected (§11 item 17):** `ls vault/work` is HardDeny under D-145 item 3, a change against `dev`'s M1-03 finding 5.
4. **Frozen files:** P5 may change P1, P2 and P3's files where review 1 requires it, listing each change in its handoff for the review to check:
   - `classify_cd`'s `tool_name` (already done);
   - CR-P5-1 in `classify_home_readonly`;
   - the cwd after `eval`, `source` and `.` (finding 4);
   - moving CR-P5-2's parity tests, so no kept-for-tests code is left;
   - P1's lexer for item 2.

   Public signatures stay the same unless a CR is approved. This closes CR-P5-1 and CR-P5-2 inside P5, with no D-120 exception.

The orchestrator reads `grep`'s abbreviated long options (`--rec`, `--dir=recurse`) by the contract text, with no change: §6 makes unknown flags Unread, so Ask in Home and Allow under Any and FullAccess.

## D-177 — 2026-11-25 — Pedro: pause P5 after the D-155 rise in review 2
**Decided by Pedro (driver).** P5's review 2 asked for changes, and its count rose from 12 to 17 (D-155 under D-175). Round 2 (Opus 5.5, partial, branch at `145667af`) gave 1084/21/1 and 2 clippy errors, with timings no better than round 1. Most of the new defects come from `dev_readings.rs`, the from-scratch port of `dev`'s payload decoding:
- it panics on non-ASCII input;
- it misses HardDenies `dev` gave;
- it adds false HardDenies on ordinary lines.

Review 1's findings 1 and 8 are also still open. Pedro pauses P5 to rethink the plan; the branch stays as it is. The orchestrator recommended reusing `dev`'s `shell.rs`/`words.rs` as the best-effort module instead of a rewrite. Approved now, for when P5 resumes:
1. a `#[doc(hidden)]` test-only `SessionGate` constructor that takes the budget limits, so §13's properties 3 and 4 run through the gate. Public behaviour is unchanged, like M1-44's `with_withdraw_timeout`;
2. remove `HOME_READONLY_COMMANDS` from `atrium-protocol` and move the table into the test fixtures (`dev_parity` or P3's), closing review 2's finding 11.

## D-178 — 2026-11-25 — Pedro: P5 round 3 restores `dev`'s matching instead of rewriting it
**Decided by Pedro (driver).** After pausing P5 (D-177), Pedro accepts the orchestrator's plan, to launch on his go.
- **The plan:** the best-effort pass becomes `dev`'s own hard-deny matching, restored from `5c4d154f`:
  - `deny.rs`'s `analyze`/`hard_deny` path;
  - `shell.rs`;
  - `words.rs`.

  It replaces the round 2 port (`dev_readings.rs`, 1,758 lines) and any part of round 1's `evaluate/best_effort.rs` that reimplements the same matching. The worker maps that file function by function (replaced or kept as rev 4–specific) before deleting anything.
- **Allowed changes to the restored code:**
  - §8 charge points, so every step is charged before it runs, and allocations by size, with `dev`'s logic unchanged;
  - the §11/§12 drops (K7, K9, `$'…'`, globbed `cd`);
  - non-ASCII safety.
- **Everything else from rounds 1 and 2 stays.** The evaluator, the wiring, the migrated suites, and round 2's fixes for review 1's findings 3, 4, 5, 6, 9, 10 and 12. The other open findings from reviews 1 and 2 are fixed in the same round.
- **Cause, and the orchestrator's error:** the brief's item 3 listed `shell.rs` and `words.rs` for deletion, while also saying to keep "the best-effort pass's `dev` matching", which lives in them. The orchestrator's round 2 prompt then asked for a *port* of `dev`'s readings rather than a restore. Pedro asked that this kind of error be avoided. The brief's item 3 is corrected, and `docs/agents/README.md` now has a convention: briefs that delete code name what is reused and say restore, don't rewrite.
- **The writer** stays Opus 5.5 on Pedro's plan (D-176). The review stays Sonnet 5.5. D-177's two approvals (the test budget hook, removing `HOME_READONLY_COMMANDS`) apply.

## D-179 — 2026-11-26 — rodrigo: launch P5's round 3; N19's owner
**Decided by rodrigo (driver).**
1. **Go for P5's (M1-41) round 3**, the plan Pedro approved in D-178. The writer is Opus 5.5, a Claude Code subagent on rodrigo's plan, with the prompt `docs/agents/briefs/M1-41-rev4-p5-integration-round3-prompt.md`, in the worktree recreated from `agent/neon/M1-41-rev4-p5-integration` @ `145667af`. D-155 applies as D-175 set it: if review 3 doesn't come in under 17 findings, or a blocker or an interface change appears, the orchestrator brings it to the driver.
2. **N19's owner is the orchestrator** on rodrigo's shift. It characterises the flake on Linux, quiet and under load. If it reproduces, or the fix is the suggested bounded poll of `group_exists`, the orchestrator proposes a short task with a brief.

## D-180 — 2026-11-30 — rodrigo: go for M1-45 (N19)
**Decided by rodrigo (driver).** The fix for N19 runs as M1-45 (`docs/agents/briefs/M1-45-n19-supervise-leave-group-race.md`). The Linux characterisation found two races, and both are in the test, not in production code:
- the helper leaves its group before `spawn_group`'s pgid check;
- `wait_until_left` checks the old group once.

The writer is Claude Sonnet 5.5, a Claude Code subagent on rodrigo's plan, because agy and Neon usage are spent. Codex Sol reviews it, or Sonnet if Codex usage is spent.

## D-181 — 2026-11-30 — rodrigo: merge M1-45 (N19)
**Decided by rodrigo (driver).** M1-45 passes the D-120 gate:
- Codex approved it with no findings (`reviews/M1-45-n19-supervise-leave-group-race.md`).
- It is green on Linux (fmt, clippy, workspace rc=0, three core runs).
- `terminate_blocking_kills_a_leader_that_left_its_group` passed 100 of 100 quiet and 100 of 100 with the CPU oversubscribed (peak load 12.3). Before the fix it failed 1 in 100 under the same load.

The change is test-only. It merges into `dev` locally, and the code reaches origin at handoff (D-005). Pedro repeats the test on macOS on his shift.

## D-182 — 2026-11-30 — rodrigo: CR-P5-3, `SessionGate::new` drops its `PolicyEngine` parameter
**Decided by rodrigo (driver), on the orchestrator's recommendation.** Review 3's finding 10 found that `SessionGate` receives a `PolicyEngine` and ignores it. Since P5, the gate evaluates with rev 4 and the filesystem itself. `DefaultPolicy` is the only implementation, the daemon (`sessions.rs`) is the only production caller, and the other callers are tests.

Option (b) of CR-P5-3: `SessionGate::new` no longer takes an engine, because the gate owns evaluation (contract §13: P5 removes `dev`'s evaluator). P5 updates the daemon and the tests, and removes `PolicyEngine`/`DefaultPolicy` if nothing else needs them. Otherwise it records what still uses them.

This closes finding 10 inside P5, with no D-120 exception. Under D-155, P5's round 5 continues, since review 4 found 9 findings after 10.

## D-183 — 2026-11-30 — rodrigo: P5's writer may run the core tests and measure time (an exception to D-123)
**Decided by rodrigo (driver).** P5's (M1-41) review count stalled at 9 (12, 17, 10, 9, 9; `reviews/M1-41-rev4-p5-integration-round5.md`), and the suites are still 2–9× slower than `dev`. Round 5's timing work, done by reading alone, changed nothing measurable (`reviews/M1-41-rev4-p5-integration-verify-r5.md`).

**Exception to D-123, for P5 only, while it is the only worker running:** P5's Opus 5.5 writer may run, in its own worktree and `target/`:
- `cargo test -p atrium-core`, any target or filter;
- `cargo clippy --workspace --all-targets -- -D warnings`;
- timings of the policy suites, prebuilt with `--no-run` and then timed;
- a profiler, if one is installed.

The orchestrator's single verification task stays the Definition of Done. The hooks' promise is unchanged: rodrigo didn't take the proposed ruling that limits rev 4's relaxations to established facts.

Round 6 is one more Opus round. If its review doesn't come in under 9 findings, it goes back to the driver.

## D-184 — 2026-12-01 — rodrigo: P5 round 10 keeps the bracket-class translation and fixes review 9's two findings
**Decided by rodrigo (driver).** P5's review count rose from 1 to 2 (`reviews/M1-41-rev4-p5-integration-round9.md`), which under D-155 goes to the driver. Both findings sit in the translation of bracket classes with quoted members (rounds 6–9):
1. globset reads a second `-` as extending the preceding range (`.npmr[a-b-d']']` became `[]a-b-d]`, which selects `a-d`, a false HardDeny on `.npmrc`);
2. the equivalence check's range expansion is not charged per range width (§8).

The orchestrator offered three options: (A) fix both in round 10; (B) translate only classes without an unquoted `-`; (C) drop the class translation and use `dev`'s reading for every class with a quoted member. It recommended C. **rodrigo chose A:** round 10 by the same Opus 5.5 writer (D-183's exception still applies), fixing both findings. A class whose emitted form globset would read with a chained range, or any form the check can't model faithfully, falls back to `dev`'s reading; each range is charged by its width before it is filled. D-155 still applies to the next count.

## D-185 — 2026-12-02 — rodrigo: merge P5 (M1-41) into `dev`
**Decided by rodrigo (driver).** P5 met D-120: Codex review 11 approved with no findings at `e57f750` (`reviews/M1-41-rev4-p5-integration-round11.md`), and round 11's verification on Linux was green (`…-verify-r11.md`). The count under D-155 went 12, 17, 10, 9, 9, 8, 3, 1, 2, 1, 0. It merged cleanly as `e6d61a5`, and the merged code is identical to the verified tree.

Round 5 moved the fuzz generator's wildcards in protected tree names into the on-disk fuzz (`adversarial_fuzz_disk`). The orchestrator asked rodrigo to confirm it together with the merge, and he raised no objection. Rev 4 is now live in `SessionGate`. Still owed before the M1 gate: the integrated rev 4 review (contract §13 step 5, the driver picks the reviewer) and `app/scripts/m1_demo.py`.

## D-186 — 2026-12-02 — rodrigo: the integrated rev 4 review is Codex, run on `dev` after the P5 merge
**Decided by rodrigo (driver).** Contract §13 step 5 asks for an integrated policy review by Codex of P5 against the whole contract "before the merge". P5 merged first (D-185), so the review runs on `dev` at `e56766f`: Codex GPT-6.1 Sol `high`, read-only (D-124). Its findings go back as rework under D-120, to P5's writer and branch (rebased on `dev`), not to a new task. The M1 gate waits on its approve.

## D-187 — 2026-12-02 — rodrigo: merge P5 rounds 12–13 (the integrated review's fixes); §13 step 5 is closed
**Decided by rodrigo (driver).** The integrated rev 4 review (D-186) found 4, then 3, then 0 findings (`reviews/rev4-integrated-review-round1.md` to `-round3.md`). P5's rounds 12 and 13 fixed them, and round 13's verification on Linux was green (`reviews/M1-41-rev4-p5-integration-verify-r13.md`). They merged as `246e126`, and the merged code is identical to the verified tree. Rev 4 is complete on `dev`.

rodrigo also gave the go to do whatever M1 work the orchestrator can still do this shift.

## D-188 — 2026-12-02 — rodrigo: merge P5 round 14 (the M1 demo's real-home defect) and M1-46 (CR-M1-44)
**Decided by rodrigo (driver).**
- **P5 round 14.** The M1 demo on rodrigo's real home failed at step 2c on `dev` @ `246e126`: in Home, `echo synthetic` was Unread, so it couldn't be remembered. The cause was that a 3,994-folder `~/.gemini` used up the protected-set builder's shared directory-open cap, which left `~/.ssh` unwalked, an AnyTarget gap. The tests missed it because they use small synthetic homes. Round 14 gives the hard-link member walks their own aggregate caps (D-145 rule 2). Integrated review round 4 approved, the verification was green, and the M1 demo passed 27/27 on the real home. Merged as `0e61623`, identical to the verified tree.
- **M1-46.** CR-M1-44 moves `ClaudeOptions::withdraw_timeout` to a public option and removes the hidden builder. Codex approved it and the verification was green. Merged as `fee151a`.

## D-189 — 2026-12-02 — orchestrator, under rodrigo's go (D-187): the live Codex checks X1–X3 ran; M1-47 fixes what they found
**Go from rodrigo (driver):** "do what you can of M1" (D-187). The orchestrator ran `fixtures/agents/codex/LIVE.md`'s probes against `codex-cli 0.167.2` on rodrigo's machine (`reviews/M1-08L-live-codex.md`, recordings on `agent/orchestrator/M1-08L-live-codex` @ `60a6cdc`). Results:
- **X1 partly verified.** `patch` approval is live-verified. Fetch and subagent spawn are ungated.
- **X2 not verified.** `request_user_input` is unavailable in Default mode.
- **X3 partly verified.** MCP is asked first. `.rules` and `"never"` bypass the gate. The hooks didn't run.

Six adapter or recorder defects were found, two of them major: a child thread's `turn/completed` ends the root turn, and the MCP approval subject is `…/elicitation`. **M1-47** fixes them, with an Opus 5.5 writer and a Codex reviewer, on a branch cut from the recordings. Coverage changes follow the recorded evidence only.

## D-190 — 2026-12-02 — rodrigo: merge M1-47 (Codex adapter fixes from the live checks)
**Decided by rodrigo (driver).** M1-47 fixed the six defects that D-189's live checks found:
- a child thread's turn completion ended the root turn;
- the MCP approval subject was `…/elicitation` instead of the tool;
- the descriptor ignored FullAccess, `.rules` and hooks;
- Fetch was misclassified on 0.167.2;
- the recorder overwrote runs and lost provenance;
- async questions were dropped.

Codex review round 2 approved with no findings, and the verification was green. It also brings the live recordings, including the orchestrator's re-runs. **X2 is live-verified in plan mode:** both the answer and the empty-answers decline end the turn cleanly. Coverage now follows the recordings: Read, Edit, Delete, Move, Search, Execute and Mcp are ProviderGated under Atrium's own launch; Fetch and Subagent are NotIntercepted.

**Still open from X3:**
- the Codex hook never ran in `x3-hooks`;
- a granular policy runs commands without asking, so Atrium must not launch Codex with one.

**Change requests in M1-47's handoff:** a shared MCP rule subject for Claude and Codex, typed question fields for MCP elicitations, and questions that survive the end of their turn.

## D-191 — 2026-12-02 — rodrigo: the Linux save-dialog check is done; fix N20 now (M1-48)
**Decided by rodrigo (driver).** rodrigo ran the D-140 manual check with `pnpm tauri dev` on KDE. Cancel, Save and picking an existing file all keep the promise: no error, a `0600` file, and the existing file never replaced. The reopened dialog lands in the process's cwd and hides the reason (N20, minor UX). rodrigo chose to fix it before the M1 gate: **M1-48**, with a Sonnet 5.5 writer and a Codex reviewer. rodrigo repeats the existing-file step afterwards.

## D-192 — 2026-12-02 — rodrigo: raise the spelling fuzz's time bound (N21)
**Decided by rodrigo (driver):** "aumente o tempo de tolerância". The `adversarial_fuzz` test `random_spellings_of_sensitive_paths_are_always_hard_denied` had a 40 s debug-build bound that failed at 42.9 s under ordinary load (N21). It becomes 120 s (M1-50, written by the orchestrator, test-only). The other wall-clock bounds are unchanged. The 60 s bound on the same file's hostile-lines fuzz has not failed.

## D-193 — 2026-12-02 — rodrigo: merge M1-48, M1-49 and M1-50
**Decided by rodrigo (driver).** All three were approved by Codex with no findings and verified green on Linux (`reviews/M1-48-*`, `M1-49-*`, `M1-50-*`).
- **M1-48 (N20):** the export dialog starts in the last export folder or home, never the cwd. After a taken name it reopens in the same folder with a free name, and the success toast names the taken file. rodrigo retested round 2 on KDE. macOS was written but not compiled: Pedro compiles it and repeats the dialog check.
- **M1-49 (X3):** the recorder trusts the probe hook the way Codex records a review. The `x3-hooks` live run shows the hook running before the approval request, so hooks stay Unknown for the gated classes.
- **M1-50 (N21, D-192):** the spelling fuzz bound goes from 40 s to 120 s.

Merged as `f44a8c2`, `314c0ef` and `73cf620`. The final combined `dev` verification follows.

## D-194 — 2026-12-02 — Pedro: slash commands in the composer (CR-22)
**Decided by Pedro (driver).** CR-22 is approved: each adapter reports its agent's slash commands as `AgentEvent::CommandsChanged`, the composer offers them in a per-thread `/` menu, pass-through commands are sent as ordinary messages, and terminal-only commands map to Atrium controls or are greyed out. It is an M2 stage 2 item (D-195). Pedro's answers to the draft's two questions:
- **Fixtures keep the command lists, with personal names scrubbed** to stable placeholders (`user-skill-1`, `plugin-a`, `project-cmd-1`). Built-in names and the structure stay. A test checks that nothing personal leaks and that the mapping is stable, and the existing fixtures are re-scrubbed offline.
- **Atrium's own commands go to M5**, with the orchestrator tools (PLAN §5 M5).

The draft was written in another session while rodrigo held the baton and was kept out of git until Pedro took it back.

## D-195 — 2026-12-02 — Pedro: M2 in two stages; the project moves into Atrium after stage 1
**Decided by Pedro (driver).** PLAN §5 M2 splits in two (proposal by the orchestrator, from the self-hosting feasibility session):
- **Stage 1 (move-in):** folders and threads with a worktree per thread; `atrium.toml` and the checks runner, able to run the definition of done one task at a time in one shared build folder (D-123); the diff view and terminal; commit and push (`gh` PRs optional, merges local).
- **Stage 2 (built from inside Atrium):** checkpoints and revert; worktree environments, port leases and previews; the auto-fix loop, `checks_*` tools, review cards with risk flags and "unverified" labelling; inline diff comments and the editor; the OpenCode and ACP adapters; the history importers and the build archive; §3.22; slash commands (CR-22).

**Stage 1 has a real gate** (review and driver sign-off, as for any milestone), and `main` moves there. PLAN §8.7's graduation now happens at stage 1's gate instead of after all of M2, with these limits until M5:
- the orchestrator tools are M5, so the orchestrator stays a Claude Code thread inside Atrium, dispatching with `Agent` and `scripts/agent-run`;
- Gemini workers still go through `agy`;
- a stable Atrium built from `main` is used to work on `dev`;
- Claude Code on its own stays the fallback.

Policy rev 4 is complete on `dev` (D-185, D-187, D-188), so the move runs on rev 4's evaluator. Nothing here starts M2 work: M1's gate comes first, and every M2 step still needs the driver's go.

## D-196 — 2026-12-02 — Pedro: §14's whole-millisecond frame reading applies to macOS too; the macOS benches pass
**Decided by Pedro (driver):** "Yes, record it". WKWebView's rAF timestamps on macOS are whole milliseconds, as WebKitGTK's are (the idle window reads 64 % "over 16.7 ms" with p50 17 ms). So D-111's reading, a frame "over 16.7 ms" is one over 1.5 × the refresh interval, applies on macOS too, and contract §14 now names both. By it the final macOS streaming runs pass: long frames 0–0.1 %, p99 18 ms. With TTI (359 / 384 ms), idle memory (83.5–89.7 MiB) and the daemon (reconnect p95 6.5 ms, idle 20.8 MiB), **the macOS benches owed for the M1 gate are done** (`docs/spikes/M1-macos-checks.md`, last section). `stream_bench.py` still applies the reading on Linux only and crashes on a run with no frames; both are noted there, unfixed.

## D-197 — 2026-12-02 — Pedro: go to write the M1 gate review brief (M1-51)
**Decided by Pedro (driver):** "Yes, write the brief". The orchestrator wrote `briefs/M1-51-gate-review.md`: the PLAN §8 gate review of M1, by GPT-6 Astra (architecture, scope, the overall verdict, a refreshed promise table, since M1-20's audit predates rev 4) and Gemini 4 Argon (security), read-only and independent, on a `dev` snapshot whose code equals `d3864400`'s. Findings go back as rework under D-120 before Pedro's sign-off. **Not in this go:** dispatching the reviewers, and the choice of stand-ins if Codex or Argon usage is out on the dispatching driver's account (the brief lists the options).

## D-198 — 2026-12-02 — Pedro: the M1 gate review will be Neon and Opus; not launched yet
**Decided by Pedro (driver):** "use neon and opus for the review", then "dont launch them". The reviewers are chosen; **launching them needs Pedro's separate go.** The stand-ins named in M1-51's brief:
- **Security (Argon's part): Gemini 4 Neon `xhigh`**, through `scripts/agent-run agy`, read-only by its prompt. Same provider as Argon.
- **Architecture, scope and the overall verdict (Astra's part): Claude Opus 5.5**, a read-only Claude Code subagent.

Both review the same snapshot, `dev` @ `c65f6d9a` (code identical to `d3864400`; moved from `ec9a3247` so the brief no longer lists the save-dialog check as owed), in the worktree `../atrium-wt/M1-51-gate-review`. Neither builds or tests (D-123 isn't at stake). Much of M1 was written by Opus, Sonnet and Neon, so neither review is fully cross-provider; each reviewer is told which parts its own provider wrote.

## D-199 — 2026-12-02 — Pedro: the macOS save-dialog check passes
**Checked by Pedro (driver), by hand:** "everything okay". On `dev` (code of `d3864400`), `pnpm tauri dev` with a throwaway `ATRIUM_HOME`, a synthetic thread exported as Markdown: the panel opened in home, not the repo; Cancel did nothing and showed no error; Save wrote the file and the toast named it; picking the existing file didn't replace it, the panel reopened in the same folder with a `(2)` name, and the toast named the taken file. This closes M1-48's macOS check (D-193) and the last manual check owed for the M1 gate. What is left is the gate review (M1-51, reviewers chosen in D-198, not launched) and Pedro's sign-off.

**Launched 2026-12-02** on Pedro's go: "Yes, launch it".

## D-200 — 2026-12-02 — Pedro: the M1 gate rework
**Decided by Pedro (driver),** answering the orchestrator's four questions on the combined findings (`reviews/M1-gate-findings.md`); he chose to go straight to rework without reproducing the blockers first.
1. **Four tasks, written by Opus 5.5** (Claude Code subagents, write-only under D-123; the orchestrator verifies each; reviews cross-provider):
   - **M1-52-gate-policy-bypasses:** B1–B3 and m1. Reviewed by Gemini 4 Neon `xhigh`, which found them.
   - **M1-53-gate-daemon:** M1 (protected service files and app), m4, m5, m7, m8, and the release-identity comment. Reviewed by Sonnet 5.5.
   - **M1-54-gate-adapters:** M2, M3, m2, m3, m9. Reviewed by Sonnet 5.5.
   - **M1-55-gate-app-scripts** (Sonnet 5.5 writes, Opus reviews): m6 and m13, plus a macOS pop-out mode for `startup_bench.py`.
   - The docs-only findings (m10's contradiction, m14, m15, m16, n1, n2, n3) the orchestrator fixes itself.
2. **Release app identity (M4): deferred to M8 packaging.** Release builds wait for signing; daily use stays on perf or debug builds until then. The misleading comment in `app/src-tauri/src/bridge.rs` is corrected in M1-53.
3. **The live run (M5): Pedro runs it on macOS, guided by the orchestrator,** after the rework merges: `docs/demos/M1-demo.md`'s live section with the real Claude Code and Codex. It also covers what it can of X1/X3's leftovers (m10).
4. **Linux reruns waived for M1 (exception to D-120):** M6's Linux §14 rows, m11's Linux runs and m12 (the KDE tray). The older Linux numbers stand for M1; they are rerun at M2 stage 1's gate. The macOS parts still run: `live_check.py` and `chat_check.py` on macOS, and the macOS pop-out number once M1-55 adds it.

**Still open, for the driver later:** §14's "reported, not gated" rows (keystroke-to-paint p95, first launch after reboot) have no harness; and `spikes/` is deleted in the gate commit (contract §2, m17). **Dispatching the four tasks needs Pedro's go.**

## D-201 — 2026-12-02 — Pedro: B3's `cd` reading; dispatch M1-52 to M1-55
**Decided by Pedro (driver):** "Yes, confirm and dispatch".
- **Rev 4 §5, "`cd`":** a `cd` only moves resolution when the model knows it runs and succeeds. A `cd` that may not run (after `&&` or `||`, in a pipeline, in the background) or may fail (its target is missing, isn't a folder, or can't be entered) is "any other `cd`": the cwd becomes unknown and later relative operands are Unread. No union of possible cwds in P2; §2's best-effort pass covers Unread parts. This is a reading of the existing text, not an amendment.
- **Dispatch:** the four tasks of D-200 start now, each from `dev` @ `54a47d1d` (this decision's commit) in its own worktree. They only write (D-123). To save disk, their `cargo check` runs share one build folder outside the worktrees (`../atrium-wt/.target-workers`), and M1-55's worktree links `app/node_modules` to the main checkout's. The orchestrator verifies each branch alone, then sends it to its reviewer.

## D-202 — 2026-12-03 — Pedro: merge M1-53 and M1-54; Linux-only tests accepted as read; two contract notes
**Decided by Pedro (driver),** answering the orchestrator's three questions after M1-53 (Sonnet round 2) and M1-54 (Sonnet round 4) were approved with no findings and verified on a merge with `dev`:
1. **Merge both into `dev` now** (local; code is pushed at the handoff, D-005). The orchestrator merges M1-54, then M1-53, and runs the full Definition of Done on the result. M1-55 waits for its macOS benches; M1-52 for its rework.
2. **M1-53's Linux-only tests are accepted as reviewed by reading** (an exception to D-123's "run the Definition of Done", recorded here as D-120 requires): `the_unit_drop_in_folder_is_hard_denied_under_full_access` / `_under_home`, `the_service_files_follow_the_xdg_config_home_option`, and the Linux branches of the daemon lib and lifecycle unit tests. No Linux host is available; Sonnet read them for compile errors in both rounds. They run with the Linux reruns at M2 stage 1's gate (D-200 item 4).
3. **Contract `m1.md` notes:** §4 now says the release identity is compiled in from M8 packaging on, and until then a release daemon refuses the app (D-200). §13 records the JSONL `session_started` line's additive `agent` key (`"Claude Code"`, `"Codex"`, `"Synthetic agent (test)"`).
- **Not recorded, by the driver's choice:** the reviewer's suggested decision for M1-53's app-protection rule (a missing app beside the daemon is protected when its folder has at most 4,096 entries). The rule stands as the code and the handoff describe it.

## D-203 — 2026-12-03 — Pedro: merge M1-55
**Decided by Pedro (driver):** "Merge now". M1-55 (two more Settings → Security limits; the bench scripts on the amended §14 reading with a validity check, per-platform gates, a load check, units and a macOS pop-out mode) passed Opus's round 2 review with no findings and the orchestrator's verification, and its macOS runs pass (`spikes/M1-macos-checks.md`, 2026-12-03): TTI median 363 ms / p90 387 ms, idle memory ≤ 97.2 MB, streaming 3/3 within the gate, one pop-out +36.7 MiB (reported, D-028). This closes D-200 item 4's macOS pop-out number. Merged into `dev` locally; code is pushed at the handoff.

## D-204 — 2026-12-04 — Pedro: state changed by parts outside the model; M1-52 round 5's scope
**Decided by Pedro (driver):** "Clarify: block stands". Neon's round 5 review of M1-52 found more shell forms that move the cwd or change shell state from inside a construct P1 already reads as outside the model (Unread): zsh assigning expansions `${options[autocd]::=on}`, glob qualifiers `sub(e:'cd sub':)` and `sub(+cd)`, compound assignments `options+=(autocd on)`, a brace `printf {-v,…}`, a globbed option word `command ?- cd sub`. The model keeps the earlier cwd, so a later relative read can be a hard-deny hit while the real shell reads an ordinary file: over-blocking, never an Allow. §1 ("over-approximation never produces a hard-deny hit") and §13's property 2 (a modeled hit stays HardDeny even paired with constructs outside §3/§4) pull apart on these lines, and the forms are open-ended.
- **Contract `m1-policy-rev4.md` §1 note:** a part outside the model is assumed not to change the cwd or shell state for the rest of the line; a hit found after it stays HardDeny. §1's rule covers the precise reading. Cwd changes by modeled parts stay inside the promise (D-201).
- **M1-52 round 5:** findings 1, 3, 4 and finding 2's brace and compound-assignment forms are not findings under this note. Finding 2's modeled part (`print -v`, `printf ?v`) and finding 5 (§8 charging) are rework. What M1-52 already closes in those classes stays.

## D-205 — 2026-12-04 — Pedro: a closed list of units that make the cwd unknown
**Decided by Pedro (driver):** "Closed short list". Neon's round 7 review of M1-52 again found commands that made the model's cwd unknown although they can't move it (`command -v cd`, `set +J`, `alias`, `setopt pipefail`, `read -p '[y/n] ' ans`, `echo $(cd sub)`, `export "$VAR"`, …). An unknown cwd makes later relative operands Unread, which is Allow under FullAccess and an unscoped Any rule, so each one dropped a hard-deny hit that `dev` had (`cat key_link` → the SSH key). Every round narrowed the list and the next found more: zsh's state commands are open-ended.
- **Contract `m1-policy-rev4.md` §1 note:** within the model, the cwd becomes unknown only after `cd`/`chdir`/`pushd`/`popd` that the model doesn't follow, `eval`, `source`, `.`, or a call to a function defined earlier in the line (`command -v`/`-V` is a query). Units inside a subshell, a substitution or arithmetic can't move this shell. Every other state command keeps the cwd known and only stops a later `cd` from being followed; a hit after it stays HardDeny even where zsh state it set really moved the cwd (errs toward blocking, never toward Allow). This extends D-204 to modeled state commands.
- **M1-52 round 7:** findings 1–3 are rework under this rule (the cwd stays known in every case Neon lists). Finding 4 (`print -v X -v 'options[autocd]' on; sub; cat x` is HardDeny) is settled by this note. Finding 5 (§8) is rework. M1-52's own tests that expect Unread after `setopt autocd`, `repeat 1 cd sub`, `emulate zsh -c 'cd sub'`, `options[autocd]=on`, `print -v …`, `shopt -s nullglob` and similar change to the hard-deny verdict.

## D-206 — 2026-12-06 — Pedro: the last known cwd stays checked (amends D-201)
**Decided by Pedro (driver):** "Also check last folder". Neon's round 8 review of M1-52 found seven more blockers of one kind: wherever the model's cwd became unknown although the real shell stayed put (mis-nested `((…)…)`, backquotes in redirects, a `case` arm inside `$(…)`, quotes inside `"$(…)"`, `env`/`nice`/`timeout cd`, `exec -a cd`, `time -v cd`, `cd sub | cat key_link`, `cd sub &`, a `cd` in an uncalled function body), a later relative read such as `cat key_link` (a project link to the SSH key) became Unread, which is Allow under FullAccess and an unscoped Any rule. Each needs exact shell parsing, and every round found more.
- **Contract `m1-policy-rev4.md` §5, "`cd`":** when the cwd becomes unknown, later relative operands are also resolved at the last known cwd; a hard-deny hit there stays HardDeny in every setting; otherwise the part stays Unread. D-201's "no union of possible cwds in P2" is amended for hard-deny hits only (store hits and Unread reasons found only there don't count). A line whose `cd` really moved can be blocked when the old folder holds a protected target under the same name: errs toward blocking.
- **M1-52 round 8:** findings 1–7 become at most false blocks under this rule; the writer implements D-206 and keeps only precision fixes that are cheap and safe. Finding 8 (§8, a quadratic function lookup that exhausts the budget and turns a HardDeny into Ask) is rework.

## D-207 — 2026-12-06 — Pedro: M1-52 also closes `dev`'s resolved-target gap
**Decided by Pedro (driver):** "All in M1-52". Neon's round 9 review of M1-52 (`reviews/M1-52-gate-policy-bypasses-round9.md`) found five paths to Allow under FullAccess. Findings 3–5 and part of finding 1 are in round 8's own code (a spurious recursive walk at the last known cwd that can exhaust the file-system caps; a function-set charge that grows across `-c` scopes; uncharged scans and copies; glob operands at the last known cwd not passed to `dev`; `dev`'s own walk following `env`/`nice`/`timeout cd`). Finding 2 and the rest of finding 1 look pre-existing on `dev` and are not about the cwd: `dev`'s `disk-wipe` and `recursive-delete-outside-cwd` checks never see P2's symlink-resolved redirect targets, glob matches or per-unit cwds, so `echo hi > devlink` (`devlink -> /dev/sda`) and `rm -rf vic*/dir` through a link outside the folder can reach Allow.
- **M1-52 round 9 rework:** all five findings, under D-120. Findings 1–2 get one mechanism: P2's resolved redirect targets, glob matches and per-unit (and last known) cwds reach `dev`'s `disk-wipe` and recursive-delete checks, charged under §8. No contract change.

## D-208 — 2026-12-07 — Pedro: `dev`'s deep-`cd` cost is a separate task (D-120 exception)
**Decided by Pedro (driver):** "Separate task". While verifying M1-52's round 11 rework, the orchestrator measured that `dev`'s best-effort pass (its raw-text `hard_deny`, with the cwd candidates it keeps across `;`) costs far more than linear on chains of `cd a; cat x; …` into a deep folder tree. About 9.4M of the 16.7M compute units go at 25 repetitions (~300 bytes), and the budget runs out at 50 (~600 bytes). `dev` (`54a47d1d` and the current `dev`) gives the same Ask (Exhausted) on the same lines, so this isn't from M1-52. It only ever gives Ask (instead of Allow, or instead of a later hard-deny), never Allow.
- **M1-52:** Neon round 11's finding 5 (a quadratic dedupe in M1-52's own `hooks.by_word`) is fixed and tested at a size that fits the budget. M1-52's tests don't pin `dev`'s deep-`cd` exhaustion as correct.
- **Follow-up:** a separate task after M1 makes `dev`'s best-effort cwd tracking linear on deep `cd` chains (contract §8). It's listed in `status.md` as pre-existing. Recorded as the driver's exception to D-120 for this one pre-existing issue.

## D-209 — 2026-12-07 — Pedro: P1's hit-removing facts reach `dev` only on a line P1 read in full

**Decided by Pedro (driver), on the orchestrator's recommendation ("Line rule").** Neon's round 17 review of M1-52 (`reviews/M1-52-gate-policy-bypasses-round17.md`) found four blockers. Each comes from P1 and `dev` lexing one line differently, so that `dev` matched a live unit to a different P1 unit and took its `quoted`, `tilde_literal`, `non_path` or `expanded` facts. Rounds 10 to 17 each closed one kind of mismatch and the next review found another.

**Rule:**
- The facts that remove a hit (`quoted`, `tilde_literal`, `non_path`, `expanded`, and a unit's own cwds) reach `dev` only when P1 left no part of the line Unread.
- On any line P1 left Unread, `dev` uses its own reading plus P2's additive facts (`canonical`, `matches`, `value_of`, `value_flag`, `same_as`, cwds through the merge). These can only add hits.
- Origin matching stays for fully read lines.
- `dev`'s own lexer learns the quoted-tilde rule (`~''/x` and `~""/x` are a literal `~`), so `b1_tilde_with_quoted_prefix_is_unread_and_not_home` keeps its verdicts.

**Evidence:** the orchestrator probed the rule on `31ebefe7`.
- All 11 of Neon's round 17 lines went from Allow to HardDeny under FullAccess.
- Every other atrium-core test stayed green except that one `b1` row.

**No contract change:** the contract's verdicts on lines P1 reads in full are unchanged.

## D-210 — 2026-12-07 — Pedro: `grep '~/.npmrc' f` false block is a separate task (D-120 exception)

**Decided by Pedro (driver), "Separate task".** `grep '~/.npmrc' f` is HardDeny credential-read on `dev` before M1-52, at `56d5783a` and on M1-52's head. Under §6 and §11 item 9, a pattern operand is not a candidate path, so this is a false block. It predates M1-52 and errs toward blocking.

**Follow-up:** a separate task after M1 makes pattern operands that spell `~/…` stop counting as credential paths.

## D-211 — 2026-12-07 — rodrigo: per-driver config files; higher limits on rodrigo's workspace

**Decided by rodrigo (driver).** rodrigo moved to a WSL2 machine (Ryzen 9 9900X3D, 24 threads, 72 GB for WSL). Each driver now has a config file, `docs/agents/drivers/Pedro.md` and `docs/agents/drivers/Rodrigo.md`, that the orchestrator **must read in full every time the baton is taken** (`CLAUDE.md` step 2; `scripts/handoff start` prints the path). Both start as a copy of `CLAUDE.md`'s orchestrator rules; `CLAUDE.md` now only routes to them. Pedro's file is unchanged in substance, for Pedro to fill in its *Workspace* section.

**On rodrigo's workspace only** (`Rodrigo.md` → *Workspace*):
- PLAN §8.4's concurrency table is doubled: **≤ 12 implementers at once** (Astra 2, Argon 4, Sol 6, Sonnet/Opus 6, Hydrogen/Neon 8).
- **D-123 is relaxed:** workers may build and test their own crate; up to **3 full Definition of Done runs at once**, `CARGO_BUILD_JOBS=8` each.
- Codex workers need `cargo fetch` and `pnpm install` run on the host first (their sandbox can't write `~/.cargo` or the pnpm store).

D-120 (task gate at 100%) and every other rule stand. Also: `scripts/handoff` falls back to `uname -n` where `hostname` is missing (the machine field was empty on this WSL).

## D-212 — 2026-12-07 — rodrigo: M1-52 round 21 uses the simpler "both readings on Unread lines" rule

**Decided by rodrigo (driver), "Regra simples".** Neon round 20 (`reviews/M1-52-gate-policy-bypasses-round20.md`) found 2 blockers, 2 majors, 1 minor and 1 nit, after 5 findings in round 19: each round of per-word literal-tilde marks closed the listed lines and opened new ones (text lookups that let a `Literal` reading remove the home reading; marks applied on lines P1 reads in full). Pedro's session log 2026-12-07 left this as the fallback.

**Rule (round 21):**
- On a line P1 does **not** read in full (P1-Unread or P1-Exhausted), `dev` reads every `~` that has quoting or an escape near it (in the word, the brace word or the split value that carries it, after brace expansion) **both ways**: home and the literal `./~…` at each candidate cwd. A literal reading never replaces or removes the home reading, and no lookup by text can remove a reading; readings only add.
- On a line P1 reads in full, `dev` adds no literal-tilde readings of its own: P1/P2's exact reading decides (D-209 unchanged).
- **Accepted cost:** false HardDeny on `rm -rf ~''/proj` (and the like) on an Unread line; the `b1_*` row that encodes it changes expectation, citing this decision.
- Round 21 is written by a fresh Opus 5.5 worker (the rule is a simplification, not another round of the same scheme); review stays with Neon `xhigh`. D-120 is unchanged: every round 20 finding must be closed.

## D-213 — 2026-12-08 — rodrigo: D-212's "read in full" means the whole call has no Unread part
**Decided by rodrigo (driver), "Sim, corrigir".** Neon round 21 (`reviews/M1-52-gate-policy-bypasses-round21.md`, finding 1): D-212 as written keyed `dev`'s extra literal-tilde readings on P1 alone (`!p1_unread && !p1_exhausted`, D-209's flag). On a line P1 reads in full but P2 or P3 leaves Unread (e.g. `UnknownCwd` after `true && cd sub`, `pwd || cd sub`, `cd ..`), `dev` then dropped its readings and lines reached Allow. Correction: `dev` adds no literal-tilde readings **only when the whole call is read in full (no Unread part from P1, P2 or P3)**; on any other line D-212's both-ways rule applies. D-209's own flag (which facts may remove a hit) is unchanged.

## D-214 — 2026-12-08 — rodrigo: M1-52 round 22 stays with the round 21 Opus writer (escalation exception)
**Decided by rodrigo (driver), "Mesmo worker Opus".** PLAN §8.3 / D-120 escalate to another provider after 2 rework rounds that still leave blockers. Exception: D-212 restarted the design in round 21 and it is converging (round 20: 6 findings, round 21: 3), so round 22 resumes the same Opus worker, which has the code in context. Review stays with Neon `xhigh`.

## D-215 — 2026-12-08 — rodrigo: pin the Rust toolchain to 1.99.1
**Decided by rodrigo (driver).** rodrigo's new machine had cargo 1.100.1, on which `dev` was never verified: 1.100 moves test binaries (the adapters' tests can't find `claude-fake`/`codex-fake`, 63 failures) and adds a clippy lint (`atrium-agents/src/fixture.rs:228`). Pedro's Mac and rodrigo's old machine used 1.99.1. A `rust-toolchain.toml` (channel 1.99.1, clippy, rustfmt) now pins it for both drivers and every worker. Moving to 1.100 is a separate task after M1.

## D-216 — 2026-12-08 — rodrigo: dispatch M1-56 (Linux `protected_service_files` failure on `dev`)
**Decided by rodrigo (driver), "Sim, despachar agora".** `crates/atrium-daemon/tests/protected_service_files.rs::an_ordinary_approval_stays_rememberable_with_the_new_protected_paths` fails on `dev` alone on Linux (from M1-53, merged on Pedro's Mac, never run on Linux): after the fake service files are installed, `touch proj/notes.txt` asks with `unread: Some(Unread)` and `rememberable: false` instead of a rememberable, fully-read ask. It blocks the M1 gate (all checks green). M1-56 runs in parallel with M1-52 round 22 (D-211 limits).

## D-217 — 2026-12-08 — rodrigo: M1-52 round 23 is a full sweep by the same Opus writer
**Decided by rodrigo (driver), option "Opus + varredura".** Neon round 22 (`reviews/M1-52-gate-policy-bypasses-round22.md`): 2 blockers, both places where `dev` still narrows its own literal-tilde reading on a call not read in full (findings went 6 → 3 → 2). Round 23 resumes the same Opus writer (another exception to PLAN §8.3's escalation, after D-214), which must **sweep** `dev` instead of patching the listed lines: list in the handoff every place that removes or narrows a reading (home or `./~…`) or a hook/P2 hit, and for each, remove it or show it only runs on a call read in full (D-213). The M1-56 follow-up (move `build_protected_set` step 5 after step 6, `policy/v4/paths/sensitive.rs`, Neon's M1-56 review) is folded into this round (D-120: a finding in a running task's paths goes into its next round). rodrigo also gave a condition for a further failure; its wording was cut off and is to be confirmed.

## D-218 — 2026-12-08 — rodrigo: a directory change always asks; M1-52 closes with one short round
**Decided by rodrigo (driver).** After 23 rounds, Neon round 23 (`reviews/M1-52-gate-policy-bypasses-round23.md`) still found 4 majors and 1 minor, all on calls not read in full, mostly after a `cd`. rodrigo: "if these tests fail again, let's forget this and stop trying to build permissions: just ask the user when the agent wants to change directory. We're losing a lot of time here." (This was the condition cut off in D-217.)
- **Contract amendment (rev 4 §2, "A directory change always asks"):** a call with a unit that changes directory (`cd`, `chdir`, `pushd`, `popd`, `env -C`/`--chdir`), anywhere P1 or `dev`'s lexer sees it (subshells, substitutions, `eval`/`source`, `-c` scripts, `find -exec`), is at least **Ask in every setting**, including prefix, exact and Any rules and FullAccess. It is not rememberable and no rule covers it. Hard-deny hits still win. It only adds asks (stricter than before), and it is listed for Pedro's confirmation at the M1 gate.
- **Closing M1-52:** round 24 (the same Opus writer, small) implements the rule on top of round 23 with tests. Round 23's findings that need a directory change become moot (those lines now Ask or HardDeny, never Allow). Round 23's other findings get the small fixes Neon gave, if they are small; otherwise the writer lists them and the driver records an exception (a task after M1). Then one last Neon review, scoped to: the rule holds and no line that changes directory reaches Allow, plus the small fixes. If it approves, merge.

## D-219 — 2026-12-08 — orchestrator, under D-218: detect a directory change by a conservative text scan
**Taken by the orchestrator to carry out rodrigo's D-218 ("just ask when the agent wants to change directory; we're losing a lot of time"); rodrigo can revert it.** Neon round 24 (`reviews/M1-52-gate-policy-bypasses-round24.md`) found the D-218 scanners themselves incomplete (3 blockers, 1 major, 1 minor): directory changes behind `time -p`, `function f {…}`, `coproc`, `repeat`, zsh `always`, `$(command -v cd) sub`, `env -C`/`--chdir` spellings, `NAME+=value` after reserved words. Chasing each grammar form again is the loop D-218 ended. So D-218's guarantee becomes a **conservative text scan of the whole call**: after removing quote characters and backslashes, split the raw text on whitespace, shell operators and `=`; if any token's last path component, case-folded, is `cd`, `chdir`, `pushd` or `popd`, or any token starts with `--chdir` or is `-C…` on a call that also has an `env` token, the call changes directory for D-218. It errs toward asking (`grep cd notes.txt`, `echo popd` now ask too); it never makes a line Allow. The precise scanners stay; the text scan is the floor. Round 25 (same writer) implements it, fixes round 24's §8 minor, and turns Neon's round 24 lines into rows; then a final scoped review.

## D-220 — 2026-12-08 — rodrigo: merge M1-52 at round 25; Neon round 25's findings are a recorded exception
**Decided by rodrigo (driver), "Mergear e encerrar".** Neon round 25 (`reviews/M1-52-gate-policy-bypasses-round25.md`) found no regression and confirmed every directory change it listed in round 24 now asks, but found obfuscated spellings that the D-219 text scan doesn't see: `env` short-option clusters longer than 8 bytes and attached `-S'--chdir…'` payloads, `c\<newline>d` continuations, `printf`/`echo -e`-decoded payloads that `dev`'s lexer turns into `cd` units behind round 24's prefixes, and `puſhd` (U+017F). All are Unread lines: Ask in Home and under prefix rules, Allow\* only under an unscoped Any rule or FullAccess. Any text-level detection can be evaded this way, so the loop wouldn't close by itself.
- **D-120 exception:** M1-52 merges at `110e413` with these findings open. Pedro's go ("just finish after it, i want it closed, the m1") was for a clean approval; this merge is rodrigo's decision as driver.
- **Follow-up, a task after M1:** Neon's four small fixes from round 25 (no `CAP` on `-…C…` clusters and a `--chdir`/`--c` window for `-S` payloads; join `\<newline>` in the scan; apply the D-219 token check to every unit `dev`'s lexer produces, `seg.argv` and `eff`; fold U+017F), together with the earlier follow-ups: the Unread lines without a directory change from round 24's handoff (`cat $PWD/sshl/id_rsa`, `eval 'rm -rf olink/d*'`), D-208 and D-210.
- Pedro confirms D-218/D-219/D-220 at the M1 gate sign-off (they change the contract's promise for Any/FullAccess on directory changes).

## D-221 — 2026-12-08 — rodrigo: go for M1-57, M1-58 and the M2 stage 1 contract, while M1's gate waits for Pedro
**Decided by rodrigo (driver).** M1's remaining gate items are Pedro's (macOS). On rodrigo's machine `dev` @ `000bb17` passes `app/scripts/m1_demo.py` 27/27 (Linux, WSLg). Go, in parallel (D-211 limits):
- **M1-57 policy follow-ups** (D-220's list: Neon round 25's four fixes, round 24's Unread lines without a directory change, D-208's linear deep-`cd` cost, D-210's `grep '~/.npmrc' f` false block). Opus worker, Neon review.
- **M1-58 Rust 1.100** (D-215): the adapters' tests find their fake CLIs under cargo 1.100's layout, and the new clippy lint. Codex (GPT-6.1 Sol) worker, cross-provider review. The pin moves only when the driver says so.
- **M2 stage 1 contract** (PLAN §5, D-195): drafted by an Opus orchestrator subagent, reviewed by Codex; frozen only after rodrigo approves (and Pedro confirms security defaults, as for rev 4).
Branches merge into `dev` only with the driver's ok; nothing changes M1's gate scope.

## D-222 — 2026-12-08 — rodrigo: M2 stage 1 contract approved (draft 7), not yet frozen
**Decided by rodrigo (driver):** "Aprovar e seguir". `docs/contracts/m2-stage1.md` draft 7 (1075 lines, 18 tasks, method since draft 3: freeze only cross-task interfaces, safety promises S1–S18 each with a test, path ownership, limits) is approved after seven Astra rounds (25, 25, 14, 5 findings; approve with fixes twice; **approve, no findings** at round 7; `reviews/M2-stage1-contract-round1..7.md`).
- **Not frozen yet.** Before the freeze (contract §8): Pedro confirms the three [D-013] items (S1 presets, S2 `atrium.toml` trust and opt-in automatic checks, S16 daemon identity); Pedro demonstrates S16's macOS mechanism; Astra reviews the generated contract code.
- **Go now:** M2S1-01 (the orchestrator-loop spike; the contract lets it start on approval) and the orchestrator-owned contract code (contract §2's first row: declarations, stubs `unimplemented!("M2S1-xx")`, `#[ignore = "M2S1-xx"]` test stubs, schema 0002 DDL, §3.7 fixtures, deps). Implementation tasks 02–16 wait for the freeze.

## D-223 — 2026-12-08 — rodrigo: an Unread line never reaches Allow (M1-57 round 4)
**Decided by rodrigo (driver):** "Unread nunca vira Allow". M1-57 became the same loop as M1-52 (Neon rounds 1–3: 6, 5, 6 findings), almost all of one kind: a line P1 does not read in full (Unread) that `dev`'s best-effort pass misjudges and that reaches Allow (or a rememberable Ask) under Home + Any or FullAccess. Same logic as D-218:
- **Rule:** a command line with any Unread part is at least a **non-rememberable Ask in every setting**, including unscoped Any and FullAccess (this replaces rev 4 §1's Allow* for Unread lines under Any/FullAccess). HardDeny still wins: `dev`'s best-effort pass and the D-219 text scan only **add** HardDeny/Ask, never remove one.
- **M1-57 round 4:** implement the rule (contract rev 4 §1/§2 amended in the same task, with the rows that encoded Allow* on Unread lines updated citing D-223), and fix the regressions M1-57 itself introduced (Neon round 3 finding 1.2: a bounded brace expansion past `MAX_USES` dropped instead of "too large"; finding 3: `rm -rf /` via `link/..` past `/`; finding 5: `raw_hit_outside` exhausting the budget before `dev`'s HardDeny on `sudo`/`rm -rf /`/`mkfs`). Neon round 4 checks only the rule, those regressions, and that no HardDeny of `937c66f` is lost; Neon round 3's other findings close by the rule (they become Asks) or, where a HardDeny is involved, are listed for the post-M1 follow-up.
- **Pedro confirms D-223 at the M1 gate (D-013),** like D-218. M2S1-01's replay measures the extra asks.

## D-224 — 2026-12-08 — rodrigo: a rule that names the program still covers its Unread part (amends D-223)
**Decided by rodrigo (driver):** "Manter a exceção". M1-57 round 4 implemented D-223 with one exception, and M2S1-01's replay reached the same question (its change 15):
- **Rule:** a **prefix or exact rule that names the program** behind an Unread (program) part still authorizes that part (rev 4 §7; e.g. an exact rule for `python build.py`). Unscoped Any and FullAccess name no program, so under them an Unread line is still a non-rememberable Ask (D-223). HardDeny, TooLarge and Exhausted are decided first and unchanged; D-218 directory changes still always ask.
- **Why:** without it no program rule could allow anything on an Unread line, and the orchestrator thread inside Atrium could not get below ~67 asks/h (M2S1-01: ~22/h with it, given the workflow changes).
- **Accepted cost (D-223):** Any and FullAccess now ask on everyday lines P1 doesn't read in full (`cargo build`, `make`, `python x.py`, `echo done | cat`, `for` loops, `$VAR` words, bare redirects) unless a rule names the program.
- Neon reviews M1-57 round 4 under D-223 + D-224. **Pedro confirms D-218, D-223 and D-224 at the M1 gate (D-013).** (Scope widened to every call by D-225.)

## D-225 — 2026-12-08 — rodrigo: D-223 applies to every call, not only command lines
**Decided by rodrigo (driver):** "sim, pode seguir" on the orchestrator's recommendation, after Neon's M1-57 round 4 finding 3:
- **Rule:** any call with an Unread part (Read, Search/Glob, Fetch, MCP and command lines alike) is at least a non-rememberable Ask in every setting, unscoped Any and FullAccess included. D-224's exception (a prefix/exact rule naming the program) applies only to Unread (program) parts of command lines. HardDeny still wins.
- **Why:** otherwise D-223 has a trivial bypass: `cat /proc/self/environ` asks, but the Read tool or `Fetch file:///proc/self/environ` would be Allow under FullAccess. The non-command Unread cases (process-dependent paths, unresolvable paths/link loops, Unicode-equivalent protected names, globs escaping the folder) are exactly where the reader can't tell what will be read.
- **Accepted cost:** under FullAccess, a Search/Glob that hits the walk cap or uses an escaping glob asks (not rememberable). Ordinary in-project Read/Grep/Glob stay Allow. M2S1-16 measures the walk-cap rate with the spike's replay.
- M1-57 enforces it in `decide()` and moves the D-100 Allow rows to Ask. **Pedro confirms D-218, D-223, D-224 and D-225 at the M1 gate (D-013).**

## D-226 — 2026-12-09 — rodrigo: the orchestrator decides for the driver this session, and resumes itself after limits
**Decided by rodrigo (driver)** for this session (from 2026-12-09, until his next message says otherwise):
- **Decisions:** where a decision would go to the driver, the orchestrator takes what it believes is best and records it here as "decided by the orchestrator under D-226", with the reason. Milestone gates, D-013 items for Pedro, and merges to `main` stay out of scope.
- **Claude 5-hour limit:** the orchestrator schedules a wake-up for the reset time and resumes on its own.
  - **Method (2026-12-09, rodrigo):**
    - A recurring session heartbeat (`CronCreate`, every 30 minutes at :17 and :47) checks for workers or reviews stopped by a limit and resumes them once the window has reset.
    - When a limit notification gives the reset time, a one-shot wake-up is also scheduled a few minutes after it.
    - The heartbeat lives only in the running Claude Code session; it ends with the session and expires after 30 days.
- **Codex or `agy` usage limit:** re-route that work to Claude models (Sonnet or Opus) instead of pausing it. This overrides D-065 for this session. Cross-provider review still applies where it can: a Claude reviewer is used only when the other providers are unavailable, and the review notes that.

## D-227 — 2026-12-09 — orchestrator (under D-226): the M2S1-01 spike's driver decisions, as input to M2S1-16
**Decided by the orchestrator under D-226**, from `docs/spikes/M2S1-01-orchestrator.md`'s change list (Codex approved, merged `fbcced8`). These are inputs to M2S1-16, which starts after the M2 stage 1 freeze; Pedro or rodrigo can revise them before then.
- **Change 9: the orchestrator thread uses S1 Trusted.** Under D-223/D-225, FullAccess gives the same asks on the sample and also turns on the CLI's `bypassPermissions`. S1 Normal stays above 60/h because workers' edits land in sibling worktrees.
- **Change 10: no CR for worktree containment now.** Trusted covers the workers' edits in `../atrium-wt/*`. Whether a workspace's discovered worktrees (S18) count as inside the main checkout's folder is reconsidered once M2S1-16 measures Normal.
- **Change 8: D-218 stays as it is, so (a) applies: the workflow change only.** Agents stop writing `cd <dir> &&`. No CR on rev 4 §2: following a literal `cd` would relax a rule Pedro has yet to confirm at the M1 gate, and under D-223 it would help only 260 of the 913 lines.
- **Change 15: no pinned scratch script (L5 is rejected).** An `exact python3 <scratch>/run.py` rule allows whatever an agent writes there, a standing allow for agent-written code. That empties D-223/D-225 for agents. Use these instead:
  - per-program thread rules under D-224 (`prefix cargo test/check/clippy/build`, one rule per checked-in script);
  - build and test lines rewritten as single simple commands (environment from the session or `.cargo/config.toml`, no pipes or chains);
  - recurring inline scripts moved into checked-in scripts, each with its own rule;
  - Atrium Checks for whatever a rule can't cover.
- **`cargo fmt`** (not coverable today): M2S1-16 either runs it as a check or proposes a CR adding it to rev 4 §6's table.
- **Accepted consequence:** the ≤ 20 asks/h target is not reachable on the recorded workflow without L5. The forecast is L4 at 47.3/h; the C routes with Checks could go lower. M2S1-16's acceptance re-run (change 14) measures the new workflow. If it stays well above 20/h, the target or these choices are revisited with the driver, not loosened silently.

## D-228 — 2026-12-09 — orchestrator (under D-226): run the M1 gate review again (round 2) on today's `dev`
**Decided by the orchestrator under D-226.** M1-51's gate review (2026-12-02, `reviews/M1-gate-findings.md`: Neon fail, Opus pass with conditions) has had every finding turned into rework, and all of it is now merged:
- M1-52 to M1-58;
- the policy decisions D-218 to D-225.

Pedro's sign-off needs a gate review of the code he would merge to `main`, so it runs again, read-only, on `dev` @ `4d4783f`:
- **Architecture and the overall verdict:** GPT-6 Astra via Codex. It was the brief's choice; in round 1 Opus stood in because Codex usage was out.
- **Security:** Gemini 4 Neon `xhigh`, as in round 1 (D-198).

**Scope:**
- M1-51's brief.
- The status of each round 1 finding.
- What changed since `c65f6d9a`.

M2 stage 1's contract code (stubs, `#[ignore = "M2S1-xx"]`, new types; not frozen, D-222) is on `dev` but is not M1. Reviewers check only that it leaves M1's behaviour unchanged.

This is not the gate. Pedro's runs on macOS, his D-013 confirmations and his sign-off stay his. Findings go to rework under D-120.

## D-229 — 2026-12-09 — orchestrator (under D-226): M1 gate round 2 rework in three tasks; M3's argv residual is deferred
**Decided by the orchestrator under D-226.** Round 2 of the M1 gate review (D-228) found the following:
- **Astra** (`reviews/M1-gate-r2-astra.md`): pass with conditions; 1 minor finding; M3 and M6 partially fixed.
- **Neon** (`reviews/M1-gate-r2-neon.md`): **fail**. It found 4 new blockers (Allow on credentials, `atrium-self` and devices), 4 majors, 2 minors and 1 nit. Every round 1 code finding is fixed.

**Rework, under D-120**, in three tasks with disjoint paths, all running in parallel:
- **M1-59-gate-r2-policy-tools** (Opus; Neon findings 1, 2, 3 and 6): the tool model, P2, `dev`.
- **M1-60-gate-r2-policy-rules** (Opus; Neon findings 4, 5, 7, 8 and 11): `evaluate.rs` apart from the key/value aliases, `rules.rs`, the rule form, the Security text.
- **M1-61-gate-r2-daemon-adapters** (Sonnet; Neon findings 9 and 10, Astra finding 1).

Neon reviews M1-59 and M1-60; Codex Sol reviews M1-61. After the three merge, Neon and Astra re-review the gate.

**M3's residual is deferred (exception to D-120).** Codex MCP server *arguments* still reach argv; environment values no longer do. M1 passes no MCP servers (`sessions.rs`: `mcp_servers: Vec::new()`), so the residual is unreachable in M1. It must be resolved before any milestone lets a user or a workspace configure MCP servers for Codex: a secret-safe channel for arguments, or a refusal of arguments with a visible reason. Pedro may overrule this at the gate.

**M6's missing §14 rows** (keystroke→paint p95, first launch after reboot) are measurements on Pedro's macOS. They stay a gate item for Pedro (D-200).

## D-230 — 2026-12-09 — orchestrator (under D-226): modeled path tools take only the options they model; anything else is Unread
**Decided by the orchestrator under D-226**, after Neon's M1-59 round 1 review (`reviews/M1-59-gate-r2-policy-tools-round1.md`: 6 blockers, 3 majors, 1 nit). Most of those findings are options nobody modeled: `tar -T`/`--files-from`/`-I`/`--checkpoint-action`, `zip -@`, `du`/`wc --files0-from`, `diff --from-file`, `git --attr-source`, abbreviations of `--target-directory`. The tool rows list the options to **forbid**, so every option nobody thought of is allowed. That is the same open-ended loop D-223 closed for parsing.
- **Rule:** for the tools whose options can name, list or write paths, or run code, the row lists the options it **models**, as a closed list:
  - tools: `tar`/`bsdtar`/`gtar`, `zip`/`unzip`, `diff`, `du`, `wc`, `cp`, `mv`, `ln`, `install`, `sort`, `patch`, `rsync`, `tree`;
  - `git`'s global options, plus the `diff` and `push` subcommands.

  An option in such a tool that isn't on its list, or an abbreviation that isn't unique among the listed long options, makes the unit **Unread**. Under D-223/D-225 it is therefore a non-rememberable Ask in every setting. HardDeny checks still run first.
- **Ordinary use keeps working:** each row lists the common options (`cp -r/-a/-p/-v`, `tar -c/-x/-t/-z/-j/-f/-v/-C`, `git diff --stat/--name-only/--cached`, `du -s/-h`, …). M1-59 reports in its handoff which ordinary commands start asking.
- **Other modeled tools stay as they are for M1;** extending this to them is a post-M1 task. Pedro confirms D-230 at the M1 gate with D-218 to D-225.

## D-231 — 2026-12-09 — orchestrator (under D-226): D-230's lists hold only portable, inert options; one reader per tool; program names match case-insensitively
**Decided by the orchestrator under D-226**, after Neon's M1-59 round 2 review (`reviews/M1-59-gate-r2-policy-tools-round2.md`: 7 blockers, 2 majors, 2 minors). D-230 closed the "options nobody modeled" loop, but the lists themselves now carry the risk:
- options whose arity or meaning differs between implementations (GNU vs `bsdtar`/macOS `tar -W`/`-H`, Info-ZIP `-lf`, `install -S`);
- options that run code or follow links (`patch -e/-g/--follow-symlinks`, `tree -l -o`);
- a second parser (`dev`'s `force_push`) that reads `git push` differently from the table.

Each list entry is one more chance to be wrong, so the lists shrink to what can't be wrong:
- **A listed option must be portable and inert.** An option goes on a tool's list only if:
  - it has the same arity and meaning in every implementation Atrium can meet (GNU, BSD/macOS, busybox, Info-ZIP);
  - it does not run code, follow symbolic links, read a file list, or name a path other than as the row models.

  Everything else is Unread (D-223/D-225: a non-rememberable Ask). When in doubt, leave it out: a missing option costs one Ask, a wrong one costs an Allow.
- **One reader per tool.** Every check that reads a tool's options goes through the same `options.rs` table, including `dev`'s deny checks such as `force_push` and `disk-wipe`. Two parsers of one command line must not exist.
- **Program names match ASCII-case-insensitively** (`GIT`, `Tar`), because macOS's default file system is case-insensitive.
- **No verdict from `883f5da` is lost.** Any HardDeny or Ask that `883f5da` gives must stay. A new size skip or speculative step must not drop an earlier check.
- **Review scope:** in later rounds, "option X should be modeled" is not a finding. An option that is listed but is not portable or not inert is a finding.

Pedro confirms D-231 at the M1 gate with D-218 to D-230.

## D-232 — 2026-12-09 — orchestrator (under D-226): MCP "not a path" rule is measured on a normalized value, in characters
**Decided by the orchestrator under D-226**, after Neon's M1-60 round 5 review (`reviews/M1-60-gate-r2-policy-rules-round5.md`: 1 blocker, 1 minor). The lexical "not a path" rule from round 5 measured the raw text. A path-normalizing MCP server collapses `//` and `.` before `open(2)`, so padding a real path past 4096 bytes made it skip resolution and reach Allow. Measuring the component limit in UTF-8 bytes also made ordinary 256–765-byte ASCII text ask.
- **Normalize first.** The rule measures the value after collapsing repeated `/` and dropping `.` components. `/.vol` is matched on the normalized form, ASCII-case-insensitively.
- **The rule does not apply**, so the value keeps today's resolution and Unread handling, to a value that:
  - has a `..` component;
  - contains `%` or `\`;
  - starts with a URI scheme (`name:`).

  A server may decode or translate those before opening the file.
- **Limits:**
  - **Total:** 4096 bytes or more on the normalized form. That is Linux's PATH_MAX, and macOS's is lower.
  - **Component:** more than 255 Unicode scalar values. That is the most permissive count among mainstream file systems: ext4/btrfs count bytes, HFS+ counts UTF-16 units, APFS counts characters, and each is ≥ the character count.
- **Accepted risk:** file systems that allow longer names (OpenZFS `longname`, some FUSE/NFS mounts) could open a value this rule treats as not a path. Reaching that needs a pre-existing long-named directory or link, which an earlier, checked write would have had to create. Pedro may overrule this at the M1 gate with D-218 to D-231.

## D-233 — 2026-12-09 — orchestrator (under D-226): M1 gate round 3 rework; D-230/D-231 closed lists extended to every modeled tool and every git subcommand now
**Decided by the orchestrator under D-226**, after the M1 gate round 3 reviews (`reviews/M1-gate-r3-astra.md`: pass with conditions, no new findings; `reviews/M1-gate-r3-neon.md`: fail, 4 blockers, 4 majors, 1 minor, 1 nit). Every round 2 finding is fixed.

The new findings are the same class as before: a tool or subcommand whose file effects nobody modeled. Examples are `patch`/`git apply` writing the paths named in a patch, `git grep --no-index` walking a tree, `git log --ext-diff` running code, and `curl -o` writing a device. D-230 said "other modeled tools stay as they are for M1". That left this class open, so it is pulled into M1.
- **Closed world for every row:**
  - Every program row in `TOOLS` and every `git` subcommand gets a closed list of portable, inert options (D-230/D-231). Any other option is Unread.
  - A `git` subcommand without a row is Unread.
  - A program whose file effects come from data rather than argv (patches, archives, scripts, manifests) is `DerivedDestinations`. That means a non-rememberable Ask, and HardDeny checks on its explicit operands still run.
  - Each row's audit line (D-231) goes in the handoff.
- **Rework (D-120 applies to each):**
  - **M1-62-gate-r3-policy-tools** (Opus; review: Neon) covers Neon r3 findings 1, 2, 3, 5, 6 and 7, plus the closed world above.
  - **M1-63-gate-r3-mcp-uris** (Opus; review: Neon) covers finding 4: `file:` URIs in MCP arguments, and `$HOME`/`${HOME}` forms with spaces.
  - **M1-64-gate-r3-daemon-adapters** (Sonnet; review: Codex Sol) covers findings 8 and 9.
  - Finding 10 (status wording) was already fixed in `e905baf`.
- After all three merge, Neon re-reviews the gate (round 4). Astra re-reviews only if the rework changes architecture or scope.
- **Ordinary commands that start asking** because of the closed world are accepted, as under D-231. M1-62 lists them. Pedro confirms D-233 at the gate with D-218 to D-232.

## D-234 — 2026-12-09 — orchestrator (under D-226): Linux systemd unit folders are protected whole, by resolved path, without listing
**Decided by the orchestrator under D-226**, after Codex's M1-64 round 1 review (`reviews/M1-64-gate-r3-daemon-adapters-round1.md`: 3 majors, 2 minors). Deciding at startup which unit folders to drop, or how many to list, can be gamed. A same-user process can change permissions, pad a folder, or rely on a 65th path. Listing also breaks ordinary writes on large hosts.
- **On Linux, every systemd user unit search folder is protected as a whole tree by resolved path prefix**, with no directory listing and no folded-spelling discovery. That covers the defaults, the XDG dirs and every `UnitPath` entry the manager reports. A write that resolves inside one is HardDeny `atrium-self`.
  - Systemd and Linux file systems are case-sensitive, so exact resolved paths are enough.
  - No writability filter and no per-folder listing budget.
  - `UnitPath` is accepted up to 1024 entries. Beyond that, startup records a gap that fails closed, as today.
- **Accepted risk:** a unit folder on a case-insensitive Linux file system (ext4 `casefold`, vfat) could be reached through another spelling of an ancestor. Pedro may overrule this at the M1 gate.
- **Cost:** agents can't write systemd user units at all. Ordinary project writes never list unit folders.
- The `rustix` `fs` feature in `crates/atrium-daemon/Cargo.toml` is allowed for M1-64, if it is still needed.
- **CR-26 approved (orchestrator under D-226), 2026-12-09:** a new `SessionGateConfig::atrium_protected_prefixes` field: resolved, absolute, case-sensitive prefixes. A write target whose resolved path is under one is HardDeny `atrium-self`, with no listing, no identity and no gap. It is an internal Rust API, not a wire change. M1-64's owned paths grow to cover it (`policy/v4/gate.rs`, `model.rs`, `paths/sensitive.rs`), touching `evaluate` as little as possible, because M1-62 and M1-63 change it in parallel.

## D-235 — 2026-12-09 — orchestrator (under D-226): agy is out of quota, so Neon's reviews move to Codex Sol
`agy` reports "Individual quota reached … Resets in 120h49m" (about 2026-12-14). Neon's open and future reviews (M1-62, M1-63, and the M1 gate round 4 security review) move to **GPT-6.1 Sol via Codex**, read-only. It is still a different provider from the Claude workers, so PLAN §8's cross-provider review holds. If Codex also runs out, they move to Claude Opus 5.5 (D-226), as a fresh read-only subagent that did not write the code. The rest of the review is unchanged: prompts, D-120 and severities.

## D-236 — 2026-12-09 — orchestrator (under D-226): closed list of URI schemes in MCP arguments
**Decided by the orchestrator under D-226**, after Codex's M1-63 round 1 review (`reviews/M1-63-gate-r3-mcp-uris-round1.md`: 1 blocker). Schemes other than `file:` that an MCP server may map to a local file, such as `vscode-file://…`, were resolved as literal relative paths. Listing every such scheme would never be complete, so the list closes the other way, as D-230 did for options.
- An MCP string value that starts with a URI scheme (`scheme:` per RFC 3986, followed by `/`) is read as follows:
  - **`file:`** is decoded and checked, as M1-63 does now.
  - **`http`, `https`, `ws`, `wss`** are network, so no path check. The host isn't a local path; Fetch rules apply where they exist.
  - **Any other scheme** (`vscode-file:`, `vscode-resource:`, `jar:`, `s3:`, `git+ssh:`, custom ones) makes the call **Unread**: a non-rememberable Ask.
- Prose such as `note: …` isn't a URI under this rule, because no `/` follows the colon.
- **Accepted cost:** ordinary MCP calls that pass other URIs ask. Pedro confirms D-236 with D-218 to D-235.

## D-237 — 2026-12-09 — orchestrator (under D-226): systemd discovery is judged against gated agent calls, and every path it depends on is itself protected
**Decided by the orchestrator under D-226**, after Codex's M1-64 round 4 review (`reviews/M1-64-gate-r3-daemon-adapters-round4.md`: 3 majors). Each round found a new way for "a same-user process" to steer discovery. Examples: renaming `/run/user/<uid>/systemd`, replacing a foreign ancestor through a writable parent, or chmod on a blocker behind a link.
- **Threat model.** The adversary is the agent acting through calls the gate sees. A same-user process outside Atrium can already rewrite `~/.config/systemd/user/atriumd.service` directly, so steering discovery gains it nothing. Defending against it is out of scope, as it is for every other `atrium-self` path.
  - The question for each case is: can a call the gate would Allow change what discovery sees, or plant a unit where protection was dropped?
  - Unmodeled calls are already non-rememberable Asks (D-225).
- **Protect what discovery depends on:** `/run/user/<euid>/systemd` and `/run/user/<euid>/bus` become `atrium-self` prefixes. A gated rename, replace, chmod or write there is HardDeny.
- **An unresolvable unit path keeps protection without listing:**
  - Its normalized lexical spelling is stored as a prefix.
  - So is the path of the first component that blocks traversal, found by walking the path, symlink targets included, through the gate's resolver.
  - Then any gated chmod, rename, replace or write on the blocker, or on anything under the spelling, is HardDeny.
  - There is no ownership exception and no gap.
  - Only if the blocker can't be identified is the gap raised.
- **Pedro confirms D-237** at the M1 gate, with D-218 to D-236.

## D-238 — 2026-12-09 — orchestrator (under D-226): unknown programs' implicit effects are outside the promise; service-manager controls are Unread; links on a unit path are protected
**Decided by the orchestrator under D-226**, after Codex's M1-64 round 5 review (`reviews/M1-64-gate-r3-daemon-adapters-round5.md`: 2 majors).
- **The contract makes explicit what §2 and line 23 already imply.** A program with no §6 row may get Allow under FullAccess or Any when its argv is Clear. Its effects on paths it doesn't name in argv are outside the promise, like the user's shell and repository configuration. The hard-deny promise for such a program covers the paths in its argv and redirects.
  - Asking for every unknown program would make FullAccess useless, as §1 measured.
  - Reviews don't count implicit effects of unknown programs as findings, with one exception (next point).
  - Added to `m1-policy-rev4.md` §2 "Assumptions".
- **Exception, for `atrium-self`:** the service manager is what loads `atriumd`'s configuration, so the programs that control it are **Unread (program)**. That is a non-rememberable Ask in every setting, and a rule naming the program covers it (D-224). The list:
  - `systemctl`, `systemd-run`, `busctl`, `dbus-send`, `gdbus`, `qdbus`;
  - `launchctl`, and `dbus-*` by prefix.

  It goes in the explicit outside-model table, folded by name.
- **Links on a unit path:** every symbolic link met while resolving a protected unit path is itself protected as an exact `atrium-self` path. That covers each ancestor link and each link in a target chain, so a gated `rm`, `mv`, `ln -sf` or write on it is HardDeny. It closes the ancestor-link redirect.
- Pedro confirms D-238 at the M1 gate, with D-218 to D-237.

## D-239 — 2026-12-10 — orchestrator (under D-226): missing unit-path components and `atriumd`'s own config links
**Decided by the orchestrator under D-226**, after Codex's M1-64 round 6 review (`reviews/M1-64-gate-r3-daemon-adapters-round6.md`: 2 majors).
- **Missing components:** for a unit path with a missing part, the first missing component's lexical path is protected as an exact `atrium-self` path, along with the prefix. A gated `mkdir`, `ln -s` or write that would create it is then HardDeny. Without that, an agent could create it as a link elsewhere.
- **Links inside unit folders:** only what configures `atriumd` is `atrium-self`. In every unit folder, not just the defaults, the daemon reads three names at startup: `atriumd.service`, the entries of `atriumd.service.d/`, and the entries of `service.d/`. The read is bounded, with no recursive listing. Every link target among them is protected, as `entry_and_target` already does for the default folders. If those entries can't be read, it fails closed with the gap.
- **Outside the promise:** links to other services' units, which aren't `atrium-self`. Configuration links the user or a process outside Atrium creates after startup are also outside (D-237).
- Pedro confirms D-239 with D-218 to D-238.

## D-240 — 2026-12-13 — Pedro: ask for now; a list of auto-approved commands comes later
**Decided by Pedro (driver):** "yeah i dont like that, can we change that later? we go with ask for now then we populate a list of auto aproved stuff". He was shown the D-218 to D-239 summary, with the ask rate of D-223 to D-225 (about 148 asks/h median on the replayed orchestrator sessions) called out.
- **Confirmed for the M1 gate (D-013), as the interim behaviour:** the decisions that make more calls ask: D-218, D-219, D-223, D-224, D-225, D-230, D-231, D-233, D-236 and D-238.
- **Direction:** Pedro doesn't want this ask rate to stay. A later task adds a list of auto-approved commands. Its contents and whether anything ships on by default are Pedro's to decide (D-013). It isn't M1 work and hasn't been started.
- **What the list can cover under today's contract (rev 4 §7):** simple commands whose program a rule names, such as `cargo test`. It can't cover a directory change (D-218), pipes or loops that Atrium doesn't read in full, or lines with assignments or file redirects. Covering those needs a contract change.
- **Accepted separately, same day:** asked about the six decisions that accept a risk or a delay, Pedro answered "Accept all six": D-220 (M1-52 exception), D-229 (Codex MCP arguments deferred until users can configure MCP servers), D-232, D-234, D-237 and D-239. With that, every decision the gate checklist lists for his confirmation (section 3) is confirmed.

## D-241 — 2026-12-13 — Pedro: clicking a macOS notification is fixed after M1
**Decided by Pedro (driver):** "Yes, fix it later". In the M1 live run the notification appeared, but clicking it opened Script Editor instead of Atrium.
- **Why it happens:** on macOS the daemon posts through `/usr/bin/osascript` (`CommandNotifier` in `crates/atrium-daemon/src/upkeep.rs`), so macOS gives the click to Script Editor. The click can only reach Atrium when the notification comes from a packaged app with its own bundle id.
- **Not an M1 gate item:** PLAN §3.4 and contract `m1.md` promise that the notification is posted, and it is. They say nothing about the click. It's recorded as a known issue of M1 on macOS.
- **Later task:** post from Atrium's own app bundle and open the thread on click. The orchestrator recommended doing it in M2 instead of waiting for M8 packaging; Pedro's yes was to waiting until after M1, so the milestone is settled when M2 is planned. Not started.

## D-242 — 2026-12-13 — Pedro: M1 closes without the two reported-only §14 measurements
**Decided by Pedro (driver):** "Yes, skip both", on the orchestrator's recommendation. The two rows are the first launch after a reboot and the synthetic keystroke → paint p95.
- **Why it doesn't weaken the gate:** contract `m1.md` §14 lists both under "Reported, not gated", so neither has a limit. Every gated number was measured on macOS on 2026-12-13 and is within its limit (`m1-gate-for-pedro.md`).
- **Not measured, and not to be reported as measured.** Keystroke → paint has no harness. The orchestrator suggests building one in M2, when the editor arrives; that isn't decided.
- This closes what D-200 and the gate reviews left open about these rows (M6).

## D-243 — 2026-12-13 — Pedro: the models' thinking shows in the transcript, in M2 stage 1
**Decided by Pedro (driver):** "Yes, add to M2". During the M1 live run he noticed that the models' thinking doesn't show, and it wasn't in the plan. PLAN §5, M2 stage 1 now lists it.
- **What:** a collapsible "Thinking" section with the time spent. It shows the text or summary the agent exposes, or only the time when it exposes none.
- **Today:** the protocol has `MessageKind::Reasoning`, both normalizers map it and the transcript draws it, but the live run recorded no reasoning message from either agent.
  - **Codex 0.166.0:** `turn/start` takes a `summary` setting (`auto`, `concise`, `detailed`, `none`). Atrium doesn't send it.
  - **Claude Code:** thinking blocks in the recordings (`fixtures/agents/claude`) have empty text. Whether the CLI can send it isn't known; that's the first thing to find out.
- **Not started.** It's only planned: the M2 stage 1 contract doesn't cover it yet, so it needs a change request there, and work waits for the go on M2.
- **Interface polish:** Pedro also said the interface still needs touches. The orchestrator offered to collect them in a list for him to choose from early in M2; nothing is listed yet.

## D-244 — 2026-12-13 — M1 gate signed off by Pedro; `dev` merged to `main`
**Signed off by Pedro (owner, driver):** "Yes, sign off M1". He was shown the macOS results, what wasn't tested and the known issues below. `dev` and all M1 code are pushed, and `main` moves to `dev`.
- **Basis:** the gate reviews (Astra round 3 and Codex Sol round 4, both pass with conditions and no new findings), D-240 to D-242, the macOS runs and the live run with the real Claude Code and Codex. Results: `m1-gate-for-pedro.md`.
- **Not tested, and not to be reported as tested:**
  - Linux after M1-65 and M1-66 (the last Linux run, 1594 tests, is from before them).
  - Live with Codex: "Always" and questions. Live with Claude Code: notifications and export.
  - `grantRoot` (Codex sent null) and the MCP env probe in the default permission mode.
- **Known issues M1 ships with:**
  - Clicking a macOS notification opens Script Editor (D-241).
  - Codex 0.166.0 omits `_meta.tool_name` from its MCP tool approvals, so Atrium declines them without asking. 0.167.2 sends it.
  - After a graceful daemon stop the app can take about 20 s to reconnect: its first start attempt meets the old daemon's lock, and it retries starting only every 20 attempts. After a crash it takes about a second.
  - In the Claude Code adapter the 5 s stop grace period keeps running while reading is paused by a full event buffer, so Stop can end the session (resumable, nothing lost). The Codex adapter pauses it (M1-66).
- **Deferred before M1 closed:** M3 (D-229), M4 to M8 and m12 to the M2S1 gate (D-200).
- **M2 isn't started.** Its stage 1 freeze needs S1, S2 and S16 (D-013, D-222) and an explicit go from the driver.

## D-245 — 2026-12-13 — rodrigo: S1, S2 and S16 adopted; M2 stage 1 freezes without the macOS demo; go for the first wave
**Decided by rodrigo (driver)** in four answers to the orchestrator's questions, each time the recommended option.
- **Authority:** S1, S2 and S16 are security defaults, which D-013 and `HANDOFF.md` reserve for Pedro. rodrigo was told they were waiting for Pedro and answered: "pode me perguntar o que o pedro precisaria confirmar, eu tenho autonomia para tomar essas decisões". **Pedro has not confirmed this in the repo.** D-013 itself is unchanged. The next session log puts these items first, so Pedro can object before the stage gate.
- **S1, presets:** the contract's table as written. Normal is the default. It does not settle Pedro's complaint about the ask rate; that is the auto-approve list (D-240), still not started.
- **S2, checks:** as written. Only the main checkout's `atrium.toml`, trusted by the hash of its exact bytes. Automatic checks are off by default, per workspace.
- **S16, daemon identity:** stays in stage 1.
- **S16's macOS demonstration no longer blocks the freeze.** Only the macOS half of S16 waits for it, as a separate task (M2S1-18). Until that task merges, the app on macOS checks its daemon no more than M1 does, on `dev` only. The stage gate and the macOS stable install need M2S1-18 merged.
- **Go:** once Astra approves the amendment and the contract code, the orchestrator freezes the contract and dispatches the first wave: M2S1-02, 03, 04, 05, 08 and 13a.
- **D-243 (thinking):** enters the contract through CR-27, as task M2S1-17.

## D-246 — 2026-12-13 — orchestrator (under D-226): CR-28 accepted; check error messages are cut at 256 bytes
**Decided by the orchestrator**, as rodrigo's standing instruction in D-226 allows: a technical limit, not a security default. M2S1-13a found that the frozen contract contradicts itself. The largest legal `CheckRunList` is 47.9 MB of JSON, and S14 allows 8 MiB.
- **Change:** `MAX_CHECK_ERROR_BYTES` = 256 for `CheckStatus::Error.message` and `RunOutcome::Error.message`, as `ConfigError.message` already has. The largest list then fits, and the run's log (S15) keeps the full output.
- **Who cuts:** whoever creates the message, M2S1-03 and M2S1-07a.
- **Dependency the contract missed:** M2S1-02 and M2S1-03 call `CancelToken`, whose bodies were M2S1-04's. The orchestrator wrote them (`d1bd926`, with tests) and gave the commit to the three branches. It is reviewed in M2S1-04, which merges before 02 and 03.

## D-247 — 2026-12-13 — orchestrator (under D-226): CR-29 accepted; the shared process primitives merge first
**Decided by the orchestrator**, as a technical gap, not a security default. M2S1-03 can't meet requirement 7 (SIGTERM, then SIGKILL) and S13 with the frozen `atrium-host` API.
- **Change:** `wait_exited` (sees the leader's exit without reaping it) and `request_stop` (SIGTERM to the group) in `atrium_host::supervise`.
- **Added after Codex's round 1:** `wait_group_exited`. `terminate`'s grace covers only the leader, so a descendant still cleaning up would be killed at once. Checks now use `request_stop`, then `wait_group_exited` for at most `CHECK_KILL_GRACE`, then `terminate` with no grace.
- **Own branch:** together with `CancelToken`'s bodies (D-246) they go to `agent/orchestrator/M2S1-host-primitives`, reviewed by Codex on its own. It merges before M2S1-02, 03 and 04, which replaces D-246's order.
- **macOS:** the code has macOS branches that have not run on a Mac.

## D-248 — 2026-12-13 — orchestrator (under D-226): CR-30 and CR-31 accepted (terminal exit, login shell, no `portable-pty`)
**Decided by the orchestrator**, as technical gaps M2S1-04 found; the requests are on its branch.
- **CR-30:** `Pty::wait_exited` (CR-29's `LeaderExit`, without reaping; `close` must still follow) and `atrium_host::pty::login_shell()` from the passwd entry. S10 and `TerminalState::Exited.code` need both, and §2 allows the `unsafe` only in `atrium-host`.
- **CR-31:** `portable-pty` is dropped from the root and `atrium-host` manifests, the lock file, contract §2 and PLAN's diagram. The task calls the system directly, because the crate can leak the user's terminal to a process started at the same moment and reports a failed `exec` as a success.
- **Known consequence, unchanged:** S13 compares the executable. If a login shell replaces itself (`exec fish` in a profile), recovery after a daemon crash answers `Unverified` and blocks the worktree until the user clears it. Nothing is killed on a guess.

## D-249 — 2026-12-13 — orchestrator: Codex out of usage until 19:46; its first-wave work moves to Claude
Follows rodrigo's standing instruction (if Codex or `agy` reach their limits, use the Claude models), which replaces D-065's "paused, not re-routed" on this workspace.
- **M2S1-02** and **M2S1-03** are finished by Claude workers on the same branches, from Codex's committed work.
- **Reviews** that Codex would have done go to a fresh, read-only Claude Opus session that took no part in the code. Each review file names its reviewer. For these rounds the review isn't cross-provider; the M2 gate review by Codex still covers the code.

## D-250 — 2026-12-13 — orchestrator (under D-226): CR-34 accepted (`threads.reply_since_ms` in migration 0002)
Codex's review of M2S1-05 found that a failed-checks flag overwrites the time an unread reply has been waiting, so the thread moves in the oldest-first inbox when the flag clears.
- **Change:** migration 0002 adds `threads.reply_since_ms` (nullable), the time attention started for the current unread reply. The store restores it when the flag clears.
- **Why this is safe:** no build has ever applied 0002: `dev` doesn't register it yet.

## D-251 — 2026-12-13 — orchestrator (under D-226): CR-32 and CR-33 accepted
- **CR-32 (M2S1-02):** `atrium-git` may use `rustix` and `tempfile`. Both are already in the lock file. S7's no-follow folder walk needs `openat`, `mkdirat` and owner checks; `rustix` offers them safely, so **the rule stands: no `unsafe` outside `atrium-host` and the macOS app module**, tests included. `tempfile` holds the private index of S5 and requirement 5.
- **CR-33 (from M2S1-03's review):** `atrium_host::supervise::spawn_group` can fail after the process exists, and its caller can't tell. A caller would then clear the process record (S13) although something may still run. A new function says which case it was; `spawn_group` keeps its behaviour for M1. It goes into `agent/orchestrator/M2S1-host-primitives`.

## D-252 — 2026-12-13 — orchestrator (under D-226): CR-36 accepted (git: push target, hooks' environment, worktree folder)
**Decided by the orchestrator** from M2S1-02's first review. Nothing here relaxes a security default: two changes refuse or remove more than before, and the rest settles contradictions.
- **Push:** a URL that is also the name of a configured remote is refused. Git would use that remote's URL, so the commit could land in a repository the preview didn't show. Every error after the push has started is `Unknown`.
- **Environment:** git never gets repository variables (`GIT_DIR` and the like) from the daemon's environment. The four commands whose hooks run (`commit`, `merge`, `push`, `worktree add`) get none of Atrium's variables that change how a hook's own git works; paths are made literal in the argument instead.
- **Worktree folder:** a separate call creates it, so its identity is stored before git runs and recovery can remove it if it is still empty.

## D-253 — 2026-12-14 — orchestrator (under D-226): CR-37 settled (renames in a commit)
S5 says a rename needs both ids, and a commit must not read files that aren't selected (an unrelated large or unreadable file would make it fail). Both can't hold for a rename that isn't staged when only the old path is selected.
- **Decision:** the server refuses half a rename if the index records it, or if the selected new path pairs with an unselected deletion. If only the old path is selected and the new file is untracked, the commit is the deletion the user selected, no more.
- **The dialog** (M2S1-11) selects both sides of every rename that the Changes summary lists, so a user sees and commits the whole rename unless they take a side out.

## D-254 — 2026-12-14 — orchestrator (under D-226): CR-38 accepted (git: what a success has to prove)
**Decided by the orchestrator** from M2S1-02's second review; nothing relaxes a security default.
- **`Ok` from a commit, a merge, a new branch or a new worktree** now has to be proved from the repository: that this operation made it, and completely. Without proof the answer is an error or `Unknown`. Other programs (agents above all) write to the same repository at the same time, and Atrium must never report their work as the user's.
- **The daemon** cancels and awaits a git write; it never drops its future, because the cleanup would go on without the root's lock (M2S1-07a).
- **Partial clones:** content that a read has to fetch goes into the repository's own store, as with the user's git, so that it is fetched once.

## D-255 — 2026-12-14 — orchestrator (under D-226): CR-39 accepted; M2S1-02 escalated to Opus
**Decided by the orchestrator** from M2S1-02's third review; nothing relaxes a security default.
- **CR-39** corrects how CR-38 proves a success of a commit, a merge and a new worktree.
- **Escalation (PLAN §8.3):** two fix rounds by Sol closed most findings, but each brought new majors. The next round goes to a new Opus 5.5 worker, and Codex Sol reviews it, so author and reviewer stay on different providers.

## D-256 — 2026-12-14 — rodrigo: CR-35, terminals on macOS
**Decided by rodrigo** (both recommended options):
- **1A: the minimum is macOS 14.2.** Only from that version on can a process be signalled without the risk of hitting another one that got its number. **Pedro confirms** that it suits his Mac and the users he has in mind. M1 itself needs only macOS 11.
- **2A: the rare wrong `Verified` on macOS is accepted and documented** (contract S10, and the text in Settings). Nothing is signalled wrongly in that case; a process may be left running in a session that was reported closed.
- **Follow-up for the macOS task (M2S1-18):** state 14.2 as the bundle's minimum system version (`tauri.conf.json`) and in the README.
