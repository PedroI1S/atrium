# Contract change requests

**History, CR-01 to CR-39.** New requests are issues labelled `contract` (`WORKFLOW.md`, D-P001).

## CR-01 — M0-06-ui-shell — 2026-10-25

Non-blocking; the spike continued with component-token stopgaps.

**Change**: add to the required token set in `docs/contracts/m0.md` §4, or state explicitly that they are component tokens a theme may omit:
- `--scrim` and `--shadow-overlay` (overlay shadow). PLAN §3.20 says every shadow is a custom property; §4's semantic list has none. The spike defines both as component-layer defaults in `base.css`.
- `--syntax-*` (keyword, string, number, comment, function, type, variable, property, punctuation). §4 says Shiki/CodeMirror themes come from `tokenColors`, but nothing says where non-Shiki surfaces (the file preview, inline code) get syntax colours. The spike uses `--syntax-*` component tokens, filled from `tokenColors` by the VS Code importer.
- `--glass-blur` (blur radius for `--surface-glass` panels). The spike defines it as a component token.

**Why**: components may only use semantic and component tokens, and these values are needed by every surface that floats or shows code.

**Affected**: M1 UI crates (token names), the theme loader's required-set validation. No Rust contract is touched.

## CR-02 — design-ui-direction — 2026-10-25

Proposal from the design session (`docs/design/ui-direction.md`, Pedro chose layout B). Non-blocking; nothing is implemented yet.

**Change** to `docs/contracts/m0.md` §4:
1. **Runtime window tokens, set by the app from user settings, never by a theme**: `--window-alpha-chrome`, `--window-alpha-content`, `--window-opacity`, `--window-blur`. A theme that defines one of these names is a load error (same rule as name collisions).
2. **Surface channel tokens**: for `surface-0`, `surface-1`, `surface-2` and `surface-overlay`, the loader also emits `--<name>-rgb` (`"R G B"`). Components paint translucent surfaces with `rgb(var(--surface-0-rgb) / var(--window-alpha-chrome))`. This works on WKWebView and WebKitGTK without relative colour syntax. Theme surfaces must therefore be opaque hex, which the contrast check already assumes.
3. **`surface-glass`** stays for overlays that are always translucent (popover backdrops). Window translucency no longer uses it.
4. **New semantic tokens** for overlays that must stay correct on a translucent surface: `--hover`, `--selected`, plus `--state-needs-you-bg`, `--state-failed-bg`, `--state-ready-bg`, `--state-running-bg`. The draft themes define them as component tokens (`hover-bg`, `selected-bg`, `state-*-bg`) until this is decided.
5. **Fold CR-01 in**: make `shadow-overlay`, `scrim` and `glass-blur` required; the draft themes define them, plus `shadow-card` and `shadow-window`.
6. **Contrast check**: add the four state colours as text on `surface-0..2` (they are used as text in the inbox and pills).

**Why**: D-023 makes window opacity a core setting, with a background-only mode and a whole-window mode (Pedro, design session). Opacity is a user setting that applies across every theme, so it can't live in theme files.

**Affected**: the theme loader (emit channel tokens, reject runtime names, extra contrast pairs), the M1 UI components (surface painting), and the draft themes in `docs/design/themes/`. No Rust contract is touched. The macOS side needs `macOSPrivateApi` (already noted in M0-06 §1), which is a distribution decision.

## CR-03 — M0-07-stream-perf — 2026-10-26

Non-blocking for M0 (the spike forwarded events as they are). Two separate problems, one proposal for the first.

**1. Wire size (what the spike measured).** `MessageCompleted.text` repeats the concatenation of all the message's deltas. A 5-minute stream at 10k tokens/s is one 12 MB message, within 4.8 MB of `MAX_FRAME_LEN` (16 MiB), and every consumer (client, bridge, webview) receives and decodes it again although the UI already holds the text.

**2. Lifecycle-fold memory (not fixed by item 1).** The M0-05 daemon peaked at 487 MB footprint at session close for this stream because `close_thread` materializes the whole event history (about 3 million envelopes, `spikes/daemon-socket/src/daemon.rs`), not because of the 12 MB completion text. Omitting that text does not remove this cost. It needs the M0-05 follow-up already listed (incremental fold or persisted open-object projections) and is out of scope here.

**Change proposed for item 1** (`crates/atrium-protocol/src/agent.rs`, M1 revision; versioned):
- Replace `MessageCompleted.text: String` by `body: MessageBody` where `MessageBody` is `Inline { text }` (whole-message providers, and short messages) or `Streamed { chars: u64, deltas: u64, sha256: String }` (the text is the in-order concatenation of the stored `MessageDelta`s of this `message_id`; `chars` is its length in Unicode scalar values, `sha256` is over its UTF-8 bytes).
- Reconstruction rule: a consumer that needs the full text concatenates the stored deltas and checks `chars` and `sha256`; a mismatch is a hard error (it indicates a lost or reordered delta), not something to patch up. Deltas of a message with a `Streamed` completion must be retained by the store at least as long as the completion (history export and resume need them).
- Protocol version bump in `Hello`/`Welcome`; the daemon keeps writing `Inline` for events recorded before the change and a reader accepts both. During one release the daemon may send `Inline` to clients that announce an older version.
- Adapters: the closing-order rule in `agent.rs` ("open messages first, `MessageCompleted` with the text so far") stays; the adapter emits `Streamed` when it has emitted deltas and `Inline` otherwise.
- Update together: UI reducers (the spike's `model.ts` reads `text.length` and would break on absent text; its `completedMismatch` check becomes `chars`/`sha256` verification), the daemon's lifecycle fold, and the concatenation fixtures in `fixtures/` (add: streamed completion with matching and non-matching hash, completion-only provider, replay across a reconnect).

**Why now**: the choice affects every adapter and reducer in M1, and the wire limit is within reach of a long single message.

**Affected**: `atrium-protocol`, `atrium-agents` adapters, daemon fold and store, UI reducers, fixtures.

## CR-04 — M0-06b-ui-shell-layout-b — 2026-10-26

Feedback on CR-02 and three small amendments to `docs/design/ui-direction.md`, from building and measuring layout B (fix round 1). Non-blocking; the spike implements what is described here.

**Change**:
1. **ui-direction §5, whole window:** replace "the window's CSS `opacity` is `a`" with "the native window alpha is `a` (`NSWindow.alphaValue` on macOS)". CSS `opacity` on the root cannot fade the native traffic lights or the window shadow, and it forces a compositing layer over the whole page. CR-02's `--window-opacity` stays as the runtime token that carries `a`; components never read it.
2. **ui-direction §3 Settings, Advanced → "Blur strength (0–48 px)":** macOS's `NSVisualEffectView` has no public radius, so the native blur behind the window is not adjustable. Either drop the row or keep it for the CSS blur of in-window overlays only (palette, popovers), which is what `--window-blur` drives in the spike. The spike shows it disabled with "macOS sets the blur radius; not adjustable".
3. **CR-02 point 2:** state that surfaces must be **six-digit** opaque hex (the loader rejects shorthand and alpha), and that `--<surface>-rgb` names are reserved derived outputs (a theme defining one is a load error, like the runtime names).
4. **Component tokens for layout B** that the Calm themes should own (the spike defines them in `base.css` for now): `advanced-width` (400 px), `panel-width-editor` (380 px), and the drag bounds `sidebar-min-width`/`sidebar-max-width`, `panel-min-width`/`panel-max-width`.
5. **Accessibility (ui-direction §5):** add "Atrium observes the OS setting (`NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification`) and repaints every window when it changes". The spike does this; re-checking on focus is not needed.

**Why**: (1) and (2) describe what the platform can do; (3)–(5) close gaps the spike hit. Details and measurements: `docs/spikes/M0-06b-ui-shell-layout-b.md` ("CR-02 feedback").

**Affected**: `docs/design/ui-direction.md` §3 and §5, the Calm theme files' `[component]` tables, CR-02's text. No Rust contract is touched.

## CR-05 — M1-10-host (orchestrator, from review) — 2026-11-09

The M1 contract (§4, and `crates/atrium-host/src/peer.rs` doc comments) names `SecCodeCreateWithAuditToken` for macOS peer verification. Sonnet's M1-10 review found it isn't in the public Security headers: it's exported, but undocumented, and linking it directly would make the daemon fail to load on a macOS that lacks it.

**Change**: in §4 and on `verify_app_peer`, "audit token → `SecCodeCreateWithAuditToken`" becomes "audit token → `SecCodeCopyGuestWithAttributes` with `kSecGuestAttributeAudit`" (the documented route to the same code object). Also make explicit that the unsigned dev-build cdhash comes from the **running** (dynamic) code object, which §4 already intends ("never a hash of the file on disk"). No signature or behaviour change. macOS 11 is the stated minimum.

**Why**: an undocumented symbol is an ABI and availability risk on the security-critical path.

**Affected**: `docs/contracts/m1.md` §4 wording, doc comments in `crates/atrium-host/src/peer.rs` (M1-10 updates them in its fix round). **Approved by Pedro (driver), 2026-11-09 (D-052)**; applied to `docs/contracts/m1.md` §4.

## CR-06 — M1-03-policy (orchestrator, from the Opus security review) — 2026-11-09

Two contract-level findings from `docs/agents/reviews/M1-03-policy.md`. They change security defaults, so they need Pedro's approval (D-013). **Approved by Pedro (driver), 2026-11-09, option (a) (D-054)**; applied to `atrium-protocol` and contract §5 and §9.

**1. `date` guard (finding 3).** On GNU `date` (Linux, and Homebrew's coreutils on macOS), `-f FILE` prints every line of FILE in an error message. In `HOME_READONLY_COMMANDS` (`crates/atrium-protocol/src/policy.rs`), the `date` entry's `forbidden` goes from `["-s", "--set"]` to `["-s", "--set", "-f", "--file"]`. BSD `date -f fmt` would then ask too. The worker's fix (resolving every suffix of a short-flag cluster) already closes the reported bypass. This is defence in depth.

**2. Remembered command rules match extra arguments (finding 12).** "Always allow `rm -rf build`" stores `CommandPrefix ["rm","-rf","build"]`, and that rule also allows `rm -rf build ~/Documents`. The options:
- (a) remembered rules match the whole argv exactly (a new `RuleMatcher::CommandExact`), and prefix rules can only be created in the rules editor. **Recommended.**
- (b) keep the prefix match and word the UI "commands starting with …".

**Affected**: `atrium-protocol` policy (`HOME_READONLY_COMMANDS`, and `RuleMatcher` under (a)), contract §5 and §9, M1-03's engine and tables, and the M1-07/M1-08 approval UI wording.

## CR-07 — M1-06-client (orchestrator) — 2026-11-10

Non-blocking. `atrium-client` is built against the wire as frozen and works with it; these are three places where the wire can't say what the client needs. Each has a stated workaround. They change `wire.rs`, so they need the driver's approval. **Decided by rodrigo (driver), 2026-11-10 (D-058): points 2 and 3 approved, point 1 put off until after the M1 gate.** Points 2 and 3 are applied to `wire.rs`, the serde shape test, `bindings/protocol.ts`, contract §6.2 and `atrium-client` (which no longer infers a removal from its own `ArchiveThread`).

**1. No way to read a range of a thread's history.** A thread is loaded by `Subscribe { after: None }`, which replays every event from its start. The client folds that into its cache and serves snapshots and older pages from there (contract §11, "paged back from the client"). Two costs:
- Opening a large thread means replaying all of it, however little the view shows.
- The cache is capped at 64 MiB per thread (`atrium_client::MAX_CACHED_THREAD_BYTES`). Past that the oldest history is dropped and can't be paged back: snapshots and pages say `truncated`. The history is still in the store and in exports.

**Change proposed:** `DaemonCommand::ReadEvents { thread_id, before: Option<EventId>, limit: u32 }` (value: events before `before`, newest first), with `Store::events_before` behind it. The client would then keep only a tail and page the rest from the daemon. Affects `wire.rs`, the `Store` trait and `SqliteStore`, M1-05, and the client's cache.

**2. A thread that is archived leaves no trace on the control lane.** `ThreadUpdated` carries a `ThreadSummary`, which has no "archived" field, and no message says a thread left the list. The client removes the thread and tells its windows (`Delivery::ThreadRemoved`) when its own `ArchiveThread` succeeds. A thread archived by anything else stays in the app's list until the next reconnect.

**Change proposed:** `ServerMessage::ThreadRemoved { thread_id }` on the control lane for inbox subscribers. Affects `wire.rs`, M1-05, and one line in the client.

**3. What follows a replaced subscription.** `wire.rs` says subscribing again "replaces the earlier subscription and replays from the new cursor". The client relies on a stronger reading: once the daemon has answered a `Subscribe`, it sends no event and no `ReplayDone` of an earlier subscription to that thread on that connection, including frames it had already queued. Without that, a late event of the old subscription can be taken for the first event of the new replay. The client drops everything for the thread between sending `Subscribe` and its answer, which is safe only with this rule. The same applies after `Unsubscribe` followed by a new `Subscribe`.

**Change proposed:** state that rule in `wire.rs` ("Session", step 2), and say which `ErrorCode` a cursor beyond the thread's last event gets (the client treats any error but `UnknownThread` on a subscribe that carried a cursor as "reload the thread from its start"). Affects `wire.rs` docs and M1-05; M1-13 should test it.

## CR-08 — M1-05-daemon (orchestrator) — 2026-11-10

Non-blocking; it needs the driver's approval because it adds a method to the frozen `Store` trait.

**`ResumeThread` can't read back how a thread was launched.** `NewThread` carries `effort` and `preset`, and the store keeps both (`threads.effort`, `threads.preset`), but nothing in `Store` returns them: `ThreadSummary` has the provider and the model only. A resumed incarnation needs both for its `SessionConfig` and its `SessionGate`.

**Workaround in M1-05 until this is decided:** a resumed thread runs with the Home preset (M1's only preset in use, contract §9) and no effort setting, so a thread started with an effort level loses it when resumed.

**Change proposed:** `Store::launch(&ThreadId) -> StoreResult<Option<NewThread>>` (the row as it was created, with the current title), implemented in `SqliteStore`'s reader. Affects `crates/atrium-core/src/lib.rs`, `store/`, and one function in the daemon.

## CR-09 — M1-05-daemon (orchestrator, from the Codex review) — 2026-11-11

**Decided (D-082, Pedro): approved.** `Recovered { cleanup: Unverified }` moves `Ended` and `Interrupted { Verified }` to `Interrupted { cleanup: Unverified }`.

Needs the driver's approval, and Pedro's, since it changes what a thread is shown as (contract §8, §10). Found by the review of M1-05 (`reviews/M1-05-daemon-codex.md`, finding 4).

**A thread that was stopped can't be shown as "cleanup unverified" afterwards.** Contract §10 says a thread whose process can't be verified "is never shown as stopped". Contract §8 and `attention::next_state` say `Ended`, `Failed` and `Interrupted` are sticky until the next start, and that a user's stop is `Ended` at once. The two meet in this order:
1. The user stops a thread (`Signal::Stopped`): it is `Ended`.
2. The adapter then fails to end its session, and the daemon's check of the provider process comes back `Unverified` (the leader is gone and its group isn't empty, or the process couldn't be inspected).
3. The daemon sends `Signal::Recovered { cleanup: Unverified }`, which `next_state` ignores because `Ended` is sticky.

The thread stays `Ended` while something of it may still be running. The same happens from `Interrupted { Verified }` (full storage, then a failed cleanup) and when the daemon is killed between the user's stop and the session's end.

**What M1-05 does until this is decided:** it sends the `Unverified` signal before the closing events, so the case is right whenever the thread was still in a live state. From a state that is already sticky, the thread keeps that state; the `SessionEnded` the daemon stores says `"the daemon restarted"` or the session's own reason, and nothing else records the doubt.

**Change proposed:** in `next_state`, `Signal::Recovered { cleanup: Unverified }` moves `Ended` and `Interrupted { cleanup: Verified }` to `Interrupted { cleanup: Unverified }` (not `Failed`, which keeps its message). Affects `crates/atrium-core/src/attention/mod.rs`, its transition table test, and the wording of contract §8.

## CR-10 — M1-05-daemon (orchestrator, from the Codex review) — 2026-11-11

Non-blocking; it adds a method to the frozen `Store` trait. Found by the review of M1-05 (finding 2).

**Recovery can't find an unfinished incarnation of an archived thread.** At its start the daemon closes every incarnation a previous daemon left unfinished (contract §5, §10). It finds them through `Store::live_processes` (incarnations with a recorded process) and `Store::threads` (which leaves archived threads out). `ArchiveThread` stops the session and archives the thread at once, so a daemon killed in between leaves an archived thread whose session never ended. If it had no recorded process (a synthetic session, or the record was already cleared), recovery never sees it.

**What M1-05 does until this is decided:** the thread's requests are expired with all the others at start, so nothing of it can be approved. Its open messages, tool calls and turn stay open in the store, and its history has no `SessionEnded`. The thread is hidden, so only an export shows it.

**Change proposed:** `Store::unfinished_incarnations() -> StoreResult<Vec<(ThreadId, u32)>>`: every thread's current incarnation that has events and no `SessionEnded`, archived or not, from the sessions table. Recovery would then use it instead of reading each listed thread's last event. Affects `crates/atrium-core/src/lib.rs`, `store/`, and `upkeep::recover`.

The same method would let recovery clear a process record whose incarnation already ended (left by a daemon killed between storing `SessionEnded` and clearing the record). `Store::live_processes` leaves ended incarnations out, so today nothing lists such a record; nothing uses it either (round 2 of the review, finding 8).

## CR-11 — M1-09a-app-shell (orchestrator) — 2026-11-12

Non-blocking for the review; needed before the merge. The M1-09a brief keeps `unsafe` denied and asks for a change request if the macOS window code can't be written without it. It can't, and the code referred to this CR without anyone writing it. Written on Pedro's shift, when M1-09a first compiled and ran on macOS.

**What needs `unsafe`.** Only `app/src-tauri/src/macos.rs`, which has `#![allow(unsafe_code)]`; the workspace lint stays `deny` everywhere else. It has four `unsafe` blocks, each with a `// SAFETY:` comment:
- three dereferences of the `NSWindow` pointer Tauri hands out (`ns_window()` returns `*mut c_void`): to set the window alpha in `set_alpha` and in `apply_to_new_window`, and to read `windowNumber` in `window_number` for the harness screenshots;
- registering the accessibility notification observer (`addObserverForName_object_queue_usingBlock`, `unsafe` in `objc2-foundation`), for "Reduce transparency" and "Increase contrast" (contract §11.1).

Nothing else in the app uses `unsafe`; `window-vibrancy` does its own.

**Change proposed:** allow `unsafe_code` in that one module (on macOS only, since it is `cfg(target_os = "macos")`), with a `// SAFETY:` comment on every block, and an Opus 5.5 audit of the four blocks before the merge, as for M1-10 (D-053). Any new `unsafe` in the app goes through a change request.

## CR-12 — M1-13-adversarial (orchestrator, from the worker's finding 6) — 2026-11-12

**Decided (D-082, Pedro): Ask, not hard-deny.** These credential stores become sensitive paths: Home asks, and a remembered rule may allow them. They are not added to the hard-deny list.

**Security default; Pedro decides (D-013).** In Home with no rules, the policy auto-allows reading credential stores that aren't on the contract's hard-deny list (§9, `HARD_DENY_DEFAULTS`). The worker's examples: `cat ~/.cargo/credentials.toml`, `~/.pypirc`, `~/.pgpass`, `~/.vault-token`, `~/.azure/accessTokens.json`, `~/.aws/sso/cache/*`, `~/.config/git/credentials`, shell history files, `~/.env`, and `git show HEAD:.npmrc`. They are tested in `crates/atrium-core/tests/adversarial_*.rs` on `agent/sonnet/M1-13-adversarial`, ignored as "M1-13 finding 6".

**Change proposed:** add these to the hard-deny credential list, with the same identity and hard-link handling as the existing entries. Also make `git show`/`git cat-file` of a path matching a credential name ask rather than auto-allow. Affects `atrium-protocol`/`atrium-core` policy defaults, contract §9, and the Settings text that lists what is protected.

**Related, for the same decision:** findings 1 and 2 (a `cd` inside a subshell or pipeline is not followed; a failing `cd` is assumed to succeed). With two ordinary prefix rules (`cd`, `cat`), `cd nope; cat .ssh/id_rsa` reaches Allow. These are engine fixes rather than contract changes, but they reach Allow on a hard-denied path, so they should be fixed before the M1 gate (worker's handoff has proposed fixes for 1, 2, 7 and 8).

## CR-13 — M1-09b-home-chat — 2026-11-13

**Decided (D-082, Pedro): approved as proposed** (`approval_at_ms`, `question_at_ms`, both off by default).

Non-blocking for M1-09b; needed by M1-13 and the M1 gate. Asked for by the M1-09b brief.

**The synthetic agent can't raise an approval or a question.** `AgentLaunch::Fake` (`crates/atrium-protocol/src/wire.rs`, `crates/atrium-daemon/src/fake.rs`) streams text and tool calls only, and it ignores `ResolveApproval` and `AnswerQuestion`. With no real provider (D-059), nothing can drive the approval ledger from a running app: the approval card, the question form, the inbox's buttons, "Always…" creating a rule, the stale refusal (`ErrorCode::Expired`) and the notifications for `NeedsApproval`/`NeedsInput` are only tested in vitest against recorded `ServerMessage` sequences (`app/src/chat/fixtures/approvals.json`), and the screenshots of those cards are seeded in the window.

**What M1-09b does until this is decided:** tests the card states against recorded sequences, and seeds the screenshot scenes locally (`app/src/chat-shots.ts`), never through the daemon.

**Change proposed:** two optional fields on `AgentLaunch::Fake`, both defaulting to "none" so existing callers and fixtures don't change:
- `approval_at_ms: Option<u64>`: at that point of each turn the agent opens a ledger ticket through the session's gate for a fixed call (`Bash`, `ToolKind::Execute`, `{"command": "echo synthetic"}`, rememberable), emits `ToolCallStarted` and `ApprovalRequested` with the ticket's id, and waits. `Allow` redeems the ticket and finishes the call as `Succeeded`; `Deny` finishes it as `Denied`; an interrupt or the turn's end withdraws it (`RequestResolved { cancelled }`).
- `question_at_ms: Option<u64>`: the agent takes a question ticket (`ToolGate::question_ticket`), emits `QuestionAsked` with one question (two options, `allow_text: true`) and waits for `AnswerQuestion`, then goes on streaming.

Affects `atrium-protocol` (`wire.rs`, the bindings, `serde_shape.rs`), `atrium-daemon` (`fake.rs`, `sessions.rs` to give the synthetic session a gate) and the wire's protocol version if added fields count as a change. M1-09b's live check and screenshot script would then use them instead of seeded events.

## CR-14 — M1-09b-home-chat — 2026-11-13

**Decided (D-082, Pedro): approved as proposed.**

Non-blocking; a user-visible setting that does nothing until it lands.

**The daemon's notifier doesn't read per-kind notification settings.** The brief asks for Settings → Notifications with on/off per kind. Contract §8 names the three kinds (`NeedsApproval`, `NeedsInput`, `Failed`) and `hub::thread_changed` posts all of them (subject to focus and `NOTIFY_MIN_INTERVAL`); no setting is consulted. `SetSetting` stores any key, so the switches can be saved, but they change nothing.

**What M1-09b does until this is decided:** the three switches store `notify_approval`, `notify_question` and `notify_failed` (booleans; absent means on) through `SetSetting`, and the section says in plain words that the background service doesn't read them yet and still notifies for all three.

**Change proposed:** name the three keys in the contract (§8) and in `atrium-daemon::commands` next to `KEEP_RUNNING_SETTING` (validated as booleans, like it), and have `hub::thread_changed` (or `attention::should_notify`) skip a reason whose setting is `false`. The hub would read them at start and on `SetSetting`. Affects `crates/atrium-daemon/src/{commands,hub,lib}.rs` and contract §8. When it lands, remove the note in `app/src/ui/Settings.tsx`.

## CR-15 — M1-09b-home-chat — 2026-11-13

**Decided (D-082, Pedro): approved: a `DeclineQuestion` command** (the first form proposed).

Non-blocking; a gap in the wire.

**A question can't be declined.** `AnswerQuestion` needs an answer for the question; there is no command that tells the agent "no answer" and lets the turn go on (providers have one: Claude Code's question tool can be dismissed). The only way out of a question the user doesn't want to answer is to interrupt the turn.

**What M1-09b does until this is decided:** the question card's second button is "Stop the turn" (it sends `SessionCommand::Interrupt`, and says so in its tooltip); the ledger then cancels the question with the turn.

**Change proposed:** either `DaemonCommand::DeclineQuestion { thread_id, incarnation, request_id }`, checked by the ledger like `AnswerQuestion` and resolved as `RequestOutcome::Cancelled` (the adapter passes the provider's own "dismissed" answer on), or a documented convention that `AnswerQuestion` with empty `answers` means declined. The first is clearer in the ledger and in the events. Affects `atrium-protocol` (`wire.rs`, bindings), the ledger (`atrium-core`), the adapters (M1-07, M1-08) and contract §5.

## CR-16 — M1 gate decisions — 2026-11-16

**Decided (D-111, Pedro): approved.**

**One damaged message makes a whole thread impossible to export.** Contract §6.1 makes a message that fails verification a hard error at reconstruction, and `ExportThread` fails with it (`handoffs/M1-11-export.md`). The store keeps such a message and only logs it.

**Change:** `ExportThread` exports the thread anyway. The damaged message is written as a clearly marked placeholder (Markdown: a "damaged message" note; JSONL: an entry marked damaged with the reason and the event range, never the patched content), and the export's result reports how many messages were damaged so the app can warn. Reconstruction for display keeps §6.1's hard error. Affects contract §6.1 and §13, `atrium-core` history/export, `atrium-daemon` `ExportThread`'s value, and the app's export action (M1-23).

## CR-17 — M1 gate decisions — 2026-11-16

**Decided (D-111, Pedro): approved.**

**Four credential stores aren't on CR-12's ask list:** `~/.gem/credentials`, `~/.terraform.d/credentials.tfrc.json`, `~/.config/op/config`, `~/.yarnrc.yml` (M1-13's finding 6, kept as the ignored test `finding_6_stores_outside_the_cr_12_list_ask_in_home`).

**Change:** add them to CR-12's list in contract §9: they ask in Home, like the others, and are never hard-denied (D-082). The Settings list (M1-23) shows them. Done in the task that fixes S5, S7, S8, S11 and K5 after M1-18 merges.

## CR-18 — M1 gate decisions — 2026-11-16

**Decided (D-111, Pedro): approved; fix in M1.**

**P2: a withdrawn request's ticket stays pending until the turn ends.** A ticket opened by an `Ask` whose request is then withdrawn (cancelled, or never followed by `can_use_tool`) stays `pending` in the ledger and counts against `MAX_PENDING_REQUESTS`. `SessionGate` has no call to withdraw it.

**Change:** add a withdraw call to `SessionGate` (contract §3/§7), which resolves the ticket as cancelled (`RequestResolved { cancelled }`) and frees its slot; the Claude and Codex adapters call it when a request is withdrawn. A test proves that withdrawn tickets no longer count against the limit.

## CR-19 — M1-23 round-3 review — 2026-11-16

**Decided (D-118, Pedro): approved; fix in the post-M1-18 batch.**

**The policy engine matches shell, wrapper and privilege-tool names case-sensitively.** macOS filesystems ignore case, so `/bin/BASH -c "…"`, `/usr/bin/ENV rm -rf ~`, `SUDO id` and `/bin/baſh -c "…"` run the real programs. But `shell.rs` (`SHELLS`, `unwrap_reading`, `payloads_of`, `env_payloads`) and `deny.rs` (`PRIV`, `is_interpreter`) compare the basename as written. So the wrapper isn't unwrapped, the `-c` payload isn't read, and `SUDO` isn't flagged as privilege escalation, even with no rules at all. Argon (review of M1-23 round 3, `docs/agents/reviews/M1-23-ui-gaps-round3.md`) rated it high for the M1 gate. The rules editor already folds names (M1-23).

**Change:** fold the command basename before every name comparison in `shell.rs` and `deny.rs`: lowercase (which also folds K U+212A), plus `ſ`→`s`, the same folds `deny.rs` already uses for paths. Tests: each spelling above gets the same verdict as its lowercase form, in every setting; no ordinary line changes. Done in the task that fixes S5, S7, S8, S11, K5 and CR-17 after M1-18 merges (same files).

## CR-20 — M1-27 batch — 2026-11-21

**Closed: approved.** rodrigo approved the text (D-136) and Pedro confirmed all 15 [D-013] items of §11 (D-157, 2026-11-24).

**Change:** contract §9's policy engine moves to three outcomes per check (exact hit, exact clear, not established), a readable shell grammar, forward glob expansion by `SessionGate` instead of pattern-versus-pattern reasoning, and one table of known tools that rules and Home's read-only list share. The full text is `docs/contracts/m1-policy-rev4.md`.

**Why:** the batch's reviews don't converge (D-135).

**Affected:** `atrium-core::policy` (`shell.rs`, `words.rs`, `deny.rs`, `engine.rs`, `gate.rs`), `atrium-protocol` `ReadOnlyCommand`, the rules editor, the Settings text for the hard-deny list, and the M1-27 batch's branches (rev 4 §11).

## CR-21 — PLAN (Pedro, with the orchestrator) — 2026-11-24

**Approved (D-160).**

**Change:** adds PLAN §3.22, agent environment awareness and first run: an environment brief over MCP with an opt-in prompt injection, role-based briefs, compaction discovery and a `ContextCompacted` event, *Settings → Agents → Environment*, and a first-launch welcome flow. Notes added to §3.2 (the injection exception) and §3.18 (the import offer is part of the welcome flow); an M2 item.

**Why:** agents that know what Atrium gives them use the approval queue and the other features instead of retrying against the gate, and the move from the user's own tools to Atrium is smoother.

**Affected:** M2 (`atrium-mcp`, the adapters' descriptors, the event enum, Settings, the first-run UI). Nothing in M1.

## CR-22 — PLAN (Pedro, with the orchestrator) — 2026-12-02

**Approved (D-194).**

**Change:** Atrium's composer gets a `/` menu that offers each agent's own slash commands, filled from what the agent reports. Commands that only exist inside a CLI's own terminal screen map to Atrium controls or are shown as unavailable.

1. **Discovery (adapters).** Each adapter reports the commands its agent offers, as a new `AgentEvent::CommandsChanged { commands: Vec<AgentCommand> }`. Each `AgentCommand` has a name, a description, an optional argument hint, a source (built-in, skill, plugin, user or project command, MCP prompt) and a kind (item 3).
   - **Claude Code:** the `system`/`init` record already lists `slash_commands`, `terminal_slash_commands`, `skills`, `plugins` and `agents`. Read them from there; descriptions may need the skill and command files themselves.
   - **Codex:** the app-server sends `skills/changed`, which `codex/normalizer.rs` drops today. Check whether there is a list request (skills, custom prompts) and what it returns.
   - **`agy` and ACP:** unknown. The adapter that lands for each one checks and records what it can report. ACP's `available_commands_update` session notification is worth checking.
   - An agent that reports nothing gets an empty list, not a guess.
2. **Fixtures keep the lists, scrubbed (Pedro).** `examples/claude-record.rs` strips these lists from `system/init` today. Instead, the recorder keeps their structure and the built-in names, and replaces every personal name (the user's skills, plugins, agents, user and project commands) with a stable placeholder (`user-skill-1`, `plugin-a`, `project-cmd-1`), the same name mapping to the same placeholder within a recording. A test checks that no personal name leaks into a fixture and that the mapping is stable. The existing fixtures are re-scrubbed with the recorder's offline mode, so the reader has real tested input.
3. **Kinds of command.**
   - **Pass-through:** skills, plugin commands, user and project commands. Atrium sends the text as an ordinary user message, and the agent runs it. This keeps the PLAN 3.2 rule: Atrium never rewrites prompts.
   - **Terminal-only:** commands that exist only in a CLI's own screen (Claude Code's `terminal_slash_commands`, and ones like `/config`, `/permissions`, `/model`, `/compact`, `/clear`, `/resume`). Each maps to an Atrium control where one exists (model picker, Settings, new thread, resume, compaction through 3.22's `ContextCompacted`), or is listed greyed out with "not available in Atrium". It is never sent as text, where it would silently do nothing.
   - The mapping table lives in one place per adapter and is covered by tests.
4. **The composer menu (frontend).** Typing `/` at the start of a message opens a filtered list for the thread's agent: name, description, source badge, argument hint. Enter inserts the command; arguments are typed after it. The list is per thread, because the folder and the agent decide which project commands exist.
5. **Atrium's own commands are not part of this change (Pedro): they go to M5,** with the orchestrator tools. When they come, they sit in the same menu under an "Atrium" source and never shadow an agent's command of the same name; a clash shows both, qualified.

**Why:** users carry skills and commands over from the CLIs they already use (`/design`, `/code-review`, their own). PLAN 3.2 already keeps each agent's skills working, but without a menu nobody knows what's available in a thread, and terminal-only commands typed into Atrium do nothing. This is part of the smooth move from the user's own tools that 3.22's welcome flow aims at.

**Affected:** `atrium-agents` (the event enum, the Claude `init` reader, the Claude recorder's scrub and its fixtures, the Codex normalizer, later the `agy` and ACP adapters), `atrium-protocol` (the new event and its TS types), the composer and the model picker in the frontend. An M2 stage 2 item (D-195), alongside 3.22; Atrium's own commands in M5. Nothing in M1.

## CR-23 — M1-47-codex-live-fixes (the worker's CR-1) — 2026-12-02

**Logged, not decided** (the M1 gate review found it unlogged, D-200 m16). **MCP rule matching across providers.** Rules match `ToolCheck::name`. Claude names MCP tools `mcp__server__tool`; Codex is now `mcp:server/tool`, so one rule can't cover both, and the names are ambiguous when a server or tool name contains `/` or `__`. Proposal: a `RuleMatcher::Mcp { server, tool }` on `ToolSubject::Mcp`. **Affected:** `atrium-protocol`, `atrium-core` policy, the rules editor. Not needed for M1.

## CR-24 — M1-47-codex-live-fixes (the worker's CR-2) — 2026-12-02

**Logged, not decided** (D-200 m16). **Real MCP elicitations.** To answer form elicitations, `Question`/`QuestionAnswer` need typed fields (string, number, boolean, enum, required) or a raw-JSON answer; URL mode needs an "open URL and confirm" question. Until then Atrium declines them. **Affected:** `atrium-protocol`, both adapters, the question form. Not needed for M1.

## CR-25 — M1-47-codex-live-fixes (the worker's CR-3) — 2026-12-02

**Logged, not decided** (D-200 m16). **Async questions.** To show Codex's `delivery: "async"` questions as cards, the contract needs a question that isn't tied to a provider request and survives the turn's end, answered by a user message, plus live evidence of how Codex takes the answer (a next turn or `turn/steer`). Today they stay as text. **Affected:** `atrium-protocol`, the Codex adapter, the app. Not needed for M1.

## CR-26 — M1-64-gate-r3-daemon-adapters — 2026-12-09

**Approved by the orchestrator under D-226 (D-234).** Implemented in M1-64 round 2b as `SessionGate::with_protected_prefixes` (a builder on the gate, not a `SessionGateConfig` field, so the ~27 config literals in tests stay untouched) plus `ProtectedSet::atrium_prefix_count`.

**Needs a decision (blocks D-234).** **A prefix-only protected path in the session gate.** D-234 asks for Linux systemd unit folders to be protected as trees by resolved path prefix, with no listing. The gate can't do that today: every entry of `SessionGateConfig::atrium_protected_paths` (and `atrium_data_paths`) goes through `build_protected_set` → `Collector::folded_spellings`, which lists every ancestor from `/` on each check (`crates/atrium-core/src/policy/v4/paths/sensitive.rs`, `folded_spellings`, step 5), and a folder that is missing, huge or unreadable raises the `AnyTarget` write gap that finding 8 describes. Nothing in the daemon can avoid that, and a daemon-side wrapper can't see the paths inside a shell line (that is P1's job).

**Proposal:** a new `SessionGateConfig::atrium_protected_prefixes: Vec<PathBuf>` (resolved, absolute, case-sensitive). `ProtectedSet` keeps them as raw prefixes: a write target whose resolved path starts with one is HardDeny `atrium-self`, in the same place the names of `atrium_protected_paths` are matched (the `spelled` roots, write-only), with no listing, no identity and no gap. `atriumd` fills it with every systemd user unit search folder (D-234). **Affected:** `atrium-core` policy (`gate.rs`, `model.rs`, `sensitive.rs`, `evaluate`), `SessionGateConfig` literals (daemon `sessions.rs`, tests). M1-64 stops at the daemon part until this is decided; round 1b's code (tree protection for the folders that don't fit) stays in place meanwhile.

## CR-27 — orchestrator — 2026-12-13 — thinking in the transcript (D-243)

**Accepted: in the frozen M2 stage 1 contract (draft 8, D-245), with the clock, unknown-time and Markdown export rules Astra's review added.** D-243 wants a collapsible "Thinking" section with the time spent, with the text when the agent exposes it and only the time when it doesn't. Today neither agent's reasoning shows.

**Evidence (2026-12-13, rodrigo's machine):**
- **Claude Code 2.1.346:** `claude -p` streams `thinking_delta` records with empty text by default. With `--thinking-display summarized` they carry text (Sonnet 5.5, one prompt at `--effort high`: 271 characters with the flag, 0 without). The flag is accepted but isn't in `--help`. Opus 5.5 didn't think on that prompt, so it is unconfirmed there.
- **Codex 0.173.0:** `turn/start` takes `summary: auto | concise | detailed | none` (generated schema). Atrium doesn't send it. No live run yet.

**Proposal:**
1. `AgentEvent::MessageCompleted` gains `#[serde(default, skip_serializing_if = "Option::is_none")] elapsed_ms: Option<u64>`, set only for `MessageKind::Reasoning`. A reasoning block without text is a completion with an empty `Inline` body and `elapsed_ms` set.
2. A new task, M2S1-17, owns both adapters' changes and the transcript's section.

**Affected:** `atrium-protocol` (`agent.rs`), every `MessageCompleted` literal (mechanical, contract code), `atrium-agents`, `app/src/chat/transcript.ts`, `app/src/ui/Transcript.tsx`.

## CR-28 — M2S1-13a-serde — 2026-12-13 — `CheckRunList` can't fit `MAX_RESPONSE_BYTES` (S14)

**Accepted by the orchestrator under D-226 (D-246), as proposed:** `MAX_CHECK_ERROR_BYTES` = 256, cut by whoever creates the message (M2S1-03 and M2S1-07a). Implemented in M2S1-13a's branch.

S14 requires a test that builds "the largest legal instance of every new response and message type, with worst-case JSON escaping" and asserts it is at most `MAX_RESPONSE_BYTES` (8 MiB). Every other new type fits, but `ListCheckRuns`'s `CheckRunList` doesn't, by a wide margin.

**Evidence** (`crates/atrium-protocol/tests/m2s1_serde.rs`, `big_run` and `s14_check_run_list_fits_max_response_bytes`): the list may hold `CHECK_RUNS_KEPT_PER_WORKTREE + MAX_QUEUED_RUNS_PER_WORKSPACE + MAX_RUNNER_SLOTS` = 56 runs. Each run may hold `MAX_CHECKS_PER_ROOT + 1` = 33 results. Each `CheckResult` may hold a 64-byte name and a `CheckStatus::Error { message }` of `MAX_TEXT_BYTES` (4096), which is 24,576 bytes once every character is a control character (`\u0001`). The largest legal instance is 47,875,729 bytes serialized, 5.7 times the limit. One `CheckRunSummary` is about 855 KB, which is fine alone (`CheckRunUpdated`, `RunChecks`).

**Proposal (smallest change):** give the two free-text error fields in check results their own cap, `MAX_CHECK_ERROR_BYTES` = 256 (as `ConfigError.message` has `MAX_CONFIG_ERROR_BYTES`): `CheckStatus::Error.message` and `RunOutcome::Error.message`. The largest list is then about 3.9 MB. Alternatives: cap `CheckRunList` by serialized bytes (like `DiffSummary`), adding an `omitted` count; or lower the list's run count.

**Affected:** `atrium-protocol` (`limits.rs`, a doc line in `checks.rs`), S14's size-limit list, the daemon's cutting of those messages (M2S1-07a).

## CR-29 — M2S1-03-checks — 2026-12-13 — safe process supervision primitives

**Accepted by the orchestrator under D-226 (D-247).** (The worker filed it as CR-28, a number M2S1-13a had already taken.) M2S1-03 must send SIGTERM and then SIGKILL after `CHECK_KILL_GRACE`, and S13 requires every process to end through `terminate`, whose precondition is an unreaped leader. The frozen API has no SIGTERM, and no way to see that the leader exited without reaping it. §2 allows `unsafe` only in `atrium-host`, so the checks runner can't do either itself. Output ending proves nothing: a process can close its output and go on, and descendants can keep it open.

**Change:** three safe functions and a struct in `atrium_host::supervise`: `wait_exited(&SupervisedChild) -> LeaderExit`, `request_stop(&SupervisedChild)` and `wait_group_exited(&SupervisedChild)`. The last one came from Codex's review: `terminate`'s grace covers only the leader, so a descendant still cleaning up after the leader exits would be killed at once. M1's items keep their behaviour. The orchestrator wrote them, with `CancelToken`'s bodies, in `agent/orchestrator/M2S1-host-primitives`, which merges before M2S1-02, 03 and 04. **macOS:** not run there yet; it goes on the list for the next macOS verification.

**Affected:** `crates/atrium-host/src/supervise.rs`, its tests, contract §2, §3.5 and M2S1-03's requirement 7.

## CR-32 — M2S1-02-git — 2026-12-13 — filesystem safety boundary and temporary-index dependency

**Accepted by the orchestrator under D-226 (D-251): use rustix 1.1.5 (fs/process) and tempfile; no unsafe in atrium-git, including tests.**

1. `crates/atrium-git/src/worktree.rs` implements S7's descriptor-relative `openat(O_NOFOLLOW)`/`mkdirat` walk and owner checks using narrowly scoped, SAFETY-commented unsafe libc calls. §2 permits unsafe only in `atrium-host` and the named macOS app module. CR-29 removes the need for the git runner's private unsafe wait probe (now removed), but provides no filesystem primitives. The Linux-only descendant test also uses unsafe `prctl`/`waitpid` to adopt and reap exactly its orphaned grandchild; it restores its subreaper flag.
   **Requested:** move these filesystem primitives and the test-only adoption helper behind safe `atrium-host` APIs, with orchestrator-owned declarations and host-task ownership of implementations. Alternatively, explicitly approve the existing worktree module and this one Linux test as narrow exceptions to §2 after security review. Do not broadly allow unsafe in atrium-git. Until the decision, work on this boundary stops; the existing implementation is retained for review, not claimed compliant.
2. `atrium-git` already uses `tempfile = "3"` for private temporary indexes and isolated repository tests. It is already locked, but is not in §2's explicit dependency allowlist for the new crates. No package was downloaded and Cargo.lock was not changed.
   **Requested:** permit the existing locked `tempfile` dependency for atrium-git (production snapshot lifetime and dev fixtures). Removing it requires a replacement secure temporary-directory lifetime implementation; substituting predictable shared filenames would weaken S5 and requirement 5.

All work independent of these decisions continues under the frozen interfaces: CR-29 group shutdown with grace; missing rename validation; bounded push outcomes; complete runtime worktree/conflict lists for the daemon's wire omission counters; tests and the complete audit handoff. S7's stored LeafId, ownership classification, write locks, and crash-recovery journal remain the daemon's responsibility under its existing frozen API, not a proposed transfer to this crate.

## CR-30 — M2S1-04-pty — 2026-12-13 — the daemon can't see a terminal's shell exit, nor find the login shell

**Accepted by the orchestrator under D-226 (D-248).** Implemented in M2S1-04 round 2. Two things that S10 and §3.3 ask of the daemon need code that §2 allows only in `atrium-host`, and §3.5 doesn't offer them:

1. **The shell's exit and its code.** S10 runs `Pty::close` on "a natural shell exit", and `TerminalState::Exited` carries `code`. `Pty` has only `resize` and `close`, and `close` returns only a `Cleanup`.
   - The reader's end of file isn't the shell's exit: a background job keeps the terminal open after the shell has gone.
   - Polling `supervise::identify(pid)` until it answers `None` would show the exit, but not the code.
   - **Proposal:** `pub fn wait_exited(&self) -> BoxFuture<'static, io::Result<LeaderExit>>` on `Pty`, CR-29's `wait_exited` for a terminal: it doesn't reap the shell, can be dropped at any point, and doesn't borrow the `Pty`, so `close(&mut self)` can be called while it is pending. `close` must still follow.
2. **The login shell.** S10 wants "the login shell from the passwd entry". Nothing in the workspace reads it (M1 uses `$SHELL`), and `getpwuid_r` needs `unsafe`. Parsing `/etc/passwd` doesn't work on macOS, where accounts are in Open Directory.
   - **Proposal:** `pub fn login_shell() -> io::Result<PathBuf>` in `atrium_host::pty`.

**Affected:** contract §3.5, `crates/atrium-host/src/pty.rs` and its tests; used by M2S1-07b.

## CR-31 — M2S1-04-pty — 2026-12-13 — `portable-pty` isn't used

**Accepted by the orchestrator under D-226 (D-248).** Applied in M2S1-04 round 2. Contract §2 adds `portable-pty` for this task and PLAN's diagram names it. `atrium_host::pty` calls the system directly instead, for these reasons, from reading version 0.9.0's `unix.rs`:

- **It can leak the user's terminal.** `openpty` opens both descriptors and only then sets close-on-exec. A process that another thread starts in between (an agent, a check) inherits the terminal and can read it and type into it. Atrium's own code opens them with `O_CLOEXEC`.
- **A failed start looks like a success.** Its child closes every descriptor above 2, the standard library's error pipe included, so `spawn` returns `Ok` when `exec` fails (a missing interpreter, the wrong architecture; it does look for the program itself first). For the same reason `spawn` can return before `exec`, when the recorded identity (S13) would be the daemon's own executable.
- **A missing folder is replaced silently** by the home folder, where S10 says cwd = the worktree.
- **It allocates between `fork` and `exec`** to list the descriptors, in a multithreaded daemon.

**Proposal:** drop `portable-pty` from the root `Cargo.toml`, `crates/atrium-host/Cargo.toml` and `Cargo.lock`, and from contract §2 and PLAN's diagram.

**Affected:** the files named above.

## CR-33 — orchestrator, from M2S1-03's review — 2026-12-13 — a failed spawn doesn't say whether a process is left

**Accepted by the orchestrator under D-226 (D-251).** `spawn_group` can fail after the process exists (its identity can't be read, or Tokio can't register its pipes). The caller can't tell this from a process that never started, so it clears the record of S13 although something may still run.

**Change:** `atrium_host::supervise::spawn_recorded`, which is `spawn_group` with a `SpawnFailure { error, cleanup }`. `spawn_group` keeps its signature and behaviour for M1. M2S1-02 and M2S1-03 use the new function: `clear` only after `Verified`, otherwise `unverified`.

**Affected:** `crates/atrium-host/src/supervise.rs`, its tests, contract §2 and §3.5, and the process runners of `atrium-git` and `atrium-checks`.

## CR-34 — M2S1-05-store — 2026-12-13 — `threads.reply_since_ms`

**Accepted by the orchestrator (D-250).** While a failed-checks flag outranks an unread reply, `attention_since_ms` shows the flag's time and the reply's own start is lost; when the flag clears the reply came back with a reconstructed time (review round 1, finding 3). Added `reply_since_ms INTEGER` (nullable) to `threads` in `schema/0002_workspaces.sql`: set when an unread reply begins (including while a flag is set), kept while it stays unread, cleared by MarkRead, and used as `attention_since_ms` whenever the reply is the shown reason.

**Affected:** `schema/0002_workspaces.sql`, contract §3.6's list of new `threads` columns, `store/writer.rs`.

## CR-35 — M2S1-04-pty — 2026-12-14 — what macOS can't guarantee when a terminal is closed

**Decided by the driver: 1A, 2A (D-256).** The code described under 1 as "now" is the one before that decision. From Codex's review of M2S1-04, round 1 (findings 3 and 4). S10 lets nothing outside the terminal's session be signalled, and S13 wants `Verified` only for an empty session. On Linux both hold. On macOS two gaps are left. The first has a safe default that costs something; the second is a very rare wrong answer. Everything here comes from reading XNU's source; none of it has run on a Mac.

**1. macOS before 14.2 can't signal a process that was checked.** Between "this pid is a job of the terminal" and `kill(pid)`, the job can exit and another process can get its pid. macOS 14.2 and later have `proc_signal_with_audittoken`, which names a pid together with its version. The kernel compares the version and signals while it holds the process, so there is no gap. It is in xnu-10002.61.3 (macOS 14.2 by Apple's release manifest), 10002.81.5, 10063, 11215 and 12377, and not in 7195, 8019, 8792, 8796, 10002.1.13 and 10002.41.9 (macOS 11 to 14.1). The code looks it up at run time.

- **What the code does before 14.2 now, without an exception:** it signals only the shell's own process group, whose number the unreaped shell keeps. An interactive shell gives every job a group of its own. Jobs that don't end by themselves with the terminal (the shell and the system send them `SIGHUP`) are **left running**, and the close answers `Unverified`, which blocks the worktree. Recovery after a daemon crash ends nobody and answers `Unverified`, unless the session is already empty.
- **Options:**
  - **A. Raise the minimum to macOS 14.2** (proposed). It closes the gap. The minimum of 11 was set in M1 for peer verification.
  - **B. Allow `kill(pid)` before 14.2.** The remaining window is the few instructions between the last check and `kill`. To be hit, another process must get that very pid within it. macOS hands pids out in order up to 99,999, so nearly all of them would have to be used in that window, or the daemon suspended exactly there for long enough.
  - **C. Keep it as it is.** Safe, but terminals with stubborn background jobs block their worktree on those versions.

**2. `Verified` has one uncovered case, on every macOS version.** The proof is a list of all processes, each of which had been found outside the session before the list was made. A new process gets its parent's session early in `fork` but appears in the list only at the end. So `Verified` is wrong if all of this happens together: a process of the terminal has several threads; one of them is inside `fork` while another calls `setsid` or exits; we look at the process in between; and that `fork` still lasts until after our next list. The child then lives on in a session that was declared empty. Nothing is signalled wrongly, but the worktree's record is cleared while a process is left.

- I found no question that XNU answers about this: whether a session id is in use is asked only inside the kernel, when it gives out pids.
- **Options:** accept it as a documented limit (proposed), or never answer `Verified` on macOS while any process exists that can't be proven never to have been in the session. The second would make closes `Unverified` as soon as someone has started a `tmux` server or another daemon from a terminal.

**Affected:** the macOS parts of `crates/atrium-host/src/pty.rs` (A and B each change a few lines), contract S10/S13 and the stated minimum macOS version.

## CR-36 — orchestrator, from M2S1-02's review — 2026-12-13 — git: the push's target, hooks' environment, and the worktree's folder

(CR-35 is kept for M2S1-04.) **Accepted by the orchestrator under D-226 (D-252).** The Claude review of M2S1-02 (round 1) found five places where the contract can't be followed as written, or where following it breaks one of its own promises:
1. **S4:** `git push -- <url>` first looks for a remote *named* `<url>`. The fixed-point rule misses that, so a push could land in a repository the preview didn't show (reproduced).
2. **S4 and S13** disagree about a push whose `confirm` fails. The remote may have changed, so it is `Unknown`.
3. **S5 and S9:** `GIT_LITERAL_PATHSPECS=1` on `git commit` also reaches the user's hooks and changes what their git commands match. The other variables Atrium sets do the same on push, merge and `worktree add`.
4. **S9** says nothing about repository variables inherited by the daemon: with `GIT_DIR` set, every command acts on another repository (reproduced).
5. **S7:** `add_worktree` created the folder itself, so the daemon couldn't store its `LeafId` before git ran, and recovery after a crash could never claim it.

**Change:** S4, S5, S7, S9, S13 and requirement 2 of M2S1-02 say so; two new functions, `create_leaf` and `remove_empty_leaf`, in `atrium-git`. `WorktreeEntry.branch` is `None` for a name that isn't UTF-8.

**Affected:** contract §3.5, §4 and §8; `atrium-git` (M2S1-02); the daemon's worktree creation and recovery (M2S1-07a), which calls the two functions.

## CR-37 — M2S1-02 worker, round 2 — 2026-12-13 — pairing unstaged renames without hashing unselected content

**Settled by the orchestrator under D-226 (D-253): the first of the two options below. The contract's S5 says so.** S5 says a rename requires both ids. The round-2 instruction for findings 6/7 says commit must not snapshot or hash files that are not selected. Those rules conflict when an unstaged rename is represented by a tracked deletion plus an unselected untracked destination: Git's rename classification depends on the destination's content, which is outside the selection.

Concrete case: commit `old`; copy its bytes to untracked `new` and remove `old`, without staging either. A full Changes snapshot classifies this as a rename. A commit request selecting only `old` has no rename metadata in CommitRequest. Its selected-only snapshot sees a deletion, while detecting that `new` is a rename requires inspecting/hashing that unselected content. Git status does not pair this untracked destination with the deletion. An inode comparison cannot settle it: copy-and-delete, or a similar-content rename, has different inodes.

**Requested decision:** either define S5's server-side pairing as renames present in the real index or detected from selected destinations against tracked deletions, or extend the validated commit input/preview with rename-pair metadata so the server can enforce the full Changes selection without hashing unselected content. Restoring a whole-worktree snapshot in commit would reintroduce finding 6 and is not proposed.

The implementation enforces indexed rename pairs and pairs found in the selected-only snapshot. Work on the unresolved unstaged/unselected-destination case stops here, as instructed; other round-2 changes and verification continue. A complete S5 conformance claim is blocked on this decision.

## CR-38 — orchestrator, from M2S1-02's review — 2026-12-14 — git: what a success has to prove

**Accepted by the orchestrator under D-226 (D-254).** Round 2 of M2S1-02's review reproduced answers that were successes of somebody else: an agent's commit returned as the user's, a merge that never happened, a worktree without files. The contract said what a failure must prove, but not what a success must.

**Change:** S5, S6 and S7 say what `Ok` needs. `Unknown` is the answer when HEAD moved without that proof. Also settled, from the same review:
- **S4:** git's own nonzero exit on a push is `Failed`, as S4's test already said.
- **S7:** what a crash between `create_leaf` and storing the `LeafId` leaves.
- **S9:** inherited pathspec variables are removed too; `GIT_TERMINAL_PROMPT` is the one variable that hooks get; `symbolic-ref` and `show-ref` (reading) are on the automatic list.
- **S13:** a failed `confirm` of a commit or merge that landed.
- **§3.5:** a method marked W is cancelled and awaited, never dropped.

**Affected:** contract §3.5 and §4; `atrium-git` (M2S1-02); the daemon's git operations (M2S1-07a).

## CR-39 — orchestrator, from M2S1-02's review — 2026-12-14 — git: CR-38's proofs, corrected

**Accepted by the orchestrator under D-226 (D-255).** Round 3 of M2S1-02's review showed that CR-38's wording was wrong in one case and too narrow in others.

**Change:**
- **S5, exit 0:** "the child of `expected_head`" can be an agent's commit that slipped in just before ours. The commit is now the one that git names in its own output, and its parent has to be `expected_head`.
- **S5, interruption:** the message is compared after git's own cleanup.
- **S5, selection:** a file that became a folder is one change, as the opposite already was. The command line is the one for large selections.
- **S6:** a hook may commit on top of the merge, as S5 allows for a commit. A branch that is merged already is a blocker in the preview.
- **S7:** a complete worktree is a success even if a `post-checkout` hook failed. Otherwise a repository with such a hook (Git LFS without `git-lfs`) could never get a worktree.

**Affected:** contract §4; `atrium-git` (M2S1-02); the texts of the Commit and Merge dialogs (M2S1-11).
