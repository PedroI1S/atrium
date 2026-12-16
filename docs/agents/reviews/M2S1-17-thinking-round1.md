# M2S1-17-thinking review (round 1)

- **Verdict:** rework
- **Commit reviewed:** `0a93b625cc214974de0c4406fa8e4e73107d4599` (merge base with `origin/dev`: `4525311dc103f8555451466950995b428254d98a`, branch `agent/sonnet/M2S1-17-thinking`, PR #39, issue #6)
- **Reviewer:** Gemini 4 Neon `high`, read-only, with light/dark screenshots (D-P013)

## Findings

1. **[Major] `app/src/chat/transcript.ts:367-379` (with `rows()` at `218-235`) — stale `rowsCache` hides a streaming thought that begins with whitespace.**
   - **Why:** If a reasoning message starts with a whitespace-only delta containing no newline (for example `" "` or `"\t"`), `BlockSplitter.feed` creates an open block `{ text: " ", closed: false }`. When `rows()` runs, it clears `splitter.structural`, sees `hasText(item) === false` and `item.elapsedMs === null`, and caches `rowsCache` without a `thinking` row. When the next delta appends visible words to that same open block, `BlockSplitter.syncOpen` updates `open.text` in place without setting `structural = true`, and `Transcript.applyOne` does not bump `this.structure`. Subsequent calls to `t.rows()` return the stale cache without the thinking row until a paragraph break starts a new block or `message_completed` arrives.
   - **Fix:** In the `message_delta` branch of `Transcript.applyOne`, record `const had = m.role === "reasoning" && hasText(m);` before `m.splitter.feed(ev.text)`, and increment `this.structure++` when `m.role === "reasoning" && !had && hasText(m)`. Add a regression test in `app/src/chat/m2s1_thinking.test.ts` (apply whitespace-only delta, assert `t.rows()` is empty, apply text delta, assert 1 `thinking` row appears).

2. **[Major] `crates/atrium-agents/src/claude/adapter.rs:747-758`, `crates/atrium-agents/tests/m2s1_thinking.rs:229-259`, `docs/agents/handoffs/M2S1-17-thinking.md:10` — Requirement 1 adapter wiring and `extra_args` precedence are untested, and the handoff overstates coverage.**
   - **Why:** `claude_flag_only_for_a_cli_that_accepts_it` only unit-tests the pure helper `thinking_display_args(version, accepted)`. Removing lines `747-758` from `Actor::args` completely un-wires Requirement 1 from `ClaudeAdapter` without breaking any test. Nothing tests that `ClaudeAdapter::start` omits `--thinking-display` for an unlisted CLI version or that an `--thinking-display` in `extra_args` suppresses the default without duplicating the flag, even though `docs/agents/handoffs/M2S1-17-thinking.md:10` lists `claude_flag_only_for_a_cli_that_accepts_it` as proving "An `--thinking-display` in the extra arguments wins." In addition, `x.starts_with("--thinking-display")` at `adapter.rs:752` matches any flag merely prefixed by that string rather than only `--thinking-display` or `--thinking-display=...`.
   - **Fix:** Tighten `adapter.rs:752` to `x == "--thinking-display" || x.starts_with("--thinking-display=")`. Add a unit test in `crates/atrium-agents/src/claude/adapter.rs` covering `Actor::args` (or an args-building helper it calls) with an accepted version and with `extra_args` overriding it, plus an integration test in `crates/atrium-agents/tests/m2s1_thinking.rs` against `claude-fake` (checking `argv.txt` has no `--thinking-display` for an unlisted `FAKE_VERSION` and passes an `extra_args` override once).

3. **[Minor] `crates/atrium-agents/src/codex/settings.rs:779-796` — unguarded profile filename join allows path traversal from untrusted project config, and `<name>.config.toml` is untested.**
   - **Why:** `profile_sets_summary` reads `dir.join(format!("{name}.config.toml"))` without validating `name`. Because `active_profile` can come from a project's `.codex/config.toml` (`settings.rs:188-193`), a profile name containing `/` or `..` (or starting with `/`, which causes `Path::join` to discard `dir`) reads outside `user_dir`. The `<name>.config.toml` fallback is also not covered by any test.
   - **Fix:** Only probe `dir.join(format!("{name}.config.toml"))` when `name` is a single normal path component (`!name.is_empty() && !name.contains('/') && !name.contains('\\') && name != "." && name != ".."`). Add unit tests in `crates/atrium-agents/src/codex/settings.rs` for `<name>.config.toml` and for rejecting traversal profile names.

4. **[Minor] `crates/atrium-agents/src/claude/normalizer.rs:617,1246`, `crates/atrium-agents/src/codex/normalizer.rs:1692` — `self.reasoning.take` is not guarded by `MessageKind::Reasoning`.**
   - **Why:** Contract §3.4 requires `elapsed_ms` to be set only for `MessageKind::Reasoning`. Calling `self.reasoning.take(&id, self.now)` unconditionally means malformed or mismatched provider output reusing a reasoning block's id on an assistant block would attach `elapsed_ms` to a `MessageKind::Assistant` completion.
   - **Fix:** Guard all three call sites with `(kind == MessageKind::Reasoning).then(|| self.reasoning.take(&id, self.now)).flatten()` (using `m.kind` in `close_messages`).

5. **[Minor] `app/src/ui/Transcript.tsx:84` — standalone running indicator dot is hidden from assistive technology.**
   - **Why:** `ThinkingRow` renders `<Show when={m().open}><Dot tone="running" /></Show>` with no adjacent status text. Per `app/src/ui/controls.tsx:9-12`, omitting `label` sets `aria-hidden="true"`, so screen readers get no indication that a thought is still in progress (unlike `ToolRow`, which prints `"Running"` next to its dot).
   - **Fix:** Pass a label such as `<Dot tone="running" label="In progress" />` (matching `controls.tsx`'s contract for standalone dots) and assert its presence while open and absence once completed in `app/src/chat/m2s1_thinking.test.ts`.

6. **[Minor] `crates/atrium-agents/tests/m2s1_thinking.rs:803-838` — Requirement 5 fixture test does not check scrubbing.**
   - **Why:** Requirement 5 specifies that the four thinking fixtures are scrubbed as M1's are, and the test's doc comment states the same, but `check_fixture` never runs sanitization assertions on `.jsonl` or `.events.json`, and `claude_golden`/`codex_golden` iterate only over hardcoded M1 lists. Once live `thinking-*` recordings are added, no automated test will catch leaked home paths, usernames, email addresses, or canary secrets in them.
   - **Fix:** Add the same scrubbing assertions used in `claude_golden::fixtures_are_sanitized` / `codex_golden::fixtures_are_sanitized` (literal pattern checks plus `Sanitizer::new(&home, &user, &[]).is_clean(...)` when `HOME` and `USER` are set) inside `check_fixture` for both `.jsonl` and `.events.json`.

7. **[Minor] `docs/agents/handoffs/M2S1-17-thinking.md:26` — absolute local home path committed in public handoff note.**
   - **Why:** Line 26 contains a hardcoded absolute home path instead of the repository's relative worktree path convention (`../atrium-wt/M2S1-17-thinking`, per `docs/agents/README.md:35` and the task brief).
   - **Fix:** Replace the absolute path on line 26 with `../atrium-wt/M2S1-17-thinking`.

8. **[Nit] `crates/atrium-agents/src/codex/adapter.rs:814,871` — duplicate `settings::inspect` on session start.**
   - **Why:** `start_session` calls `build_descriptor` and then `turn_summary`, each independently running `settings::inspect` over the filesystem, duplicating I/O and allowing a TOCTOU divergence between the descriptor and the `summary` decision.
   - **Fix:** Inspect once in `start_session` (or return `(EnforcementDescriptor, Option<&'static str>)` from `build_descriptor`) and remove the second `settings::inspect` call.

## Specific checks

- **Owned paths:** All 54 changed files stay within M2S1-17's owned paths in contract §2 plus the brief, D-P013, and handoff.
- **Changed expected outputs (req 6):** All existing recorded `.jsonl` inputs are byte-identical (0 modified). Exactly 21 existing `.events.json` files changed (8 Claude, 12 Codex, 1 Codex handmade `quota-usage`), matching the handoff's list 1-for-1; every hunk only adds textless `reasoning` completions with `elapsed_ms` (or adds `elapsed_ms` to the existing reasoning completion in `quota-usage`).
- **Claude unknown-version safety (req 1):** `THINKING_DISPLAY_VERSIONS` is empty (`&[]`), so no CLI version receives `--thinking-display` until a live recording proves it, and an older or newer CLI that refuses the flag cannot be prevented from starting. (Adapter wiring still needs tests per Finding 2.)
- **Markdown, keyboard, accessibility, screenshots (req 4):**
  - `ThinkingRow` renders body blocks through `BlockRow` (`parseMarkdown` + `renderBlocks` DOM builder, never `innerHTML`), identical to replies; `m2s1_thinking.test.ts` verifies script/onerror/`javascript:` sanitization.
  - Expandable thoughts use a native `<button type="button" class="step" aria-expanded={open()}>` (`tabIndex === 0`, global `:focus-visible` outline in `base.css`); time-only thoughts use a non-interactive `<div class="step still">` with no button or `aria-expanded`.
  - Reviewed all 6 light/dark screenshots (`thinking-closed-*`, `thinking-open-*`, `thinking-running-*`): closed with text and time (`4.2 s` + chevron), time-only (`12.7 s`, no chevron), text without time (chevron only), 34 ms (`0.0 s`, no chevron), open with formatted markdown and left rule cleanly laid out without overlap, and running at the bottom (note Finding 5 on the running dot's accessibility label).
- **The 34 ms / `"0.0 s"` display question:**
  - **Fits the contract without a contract change:** Contract §3.4 freezes `elapsed_ms: Option<u64>` in milliseconds and the Markdown export heading format (`### Reasoning (4.2 s)`), while §8 M2S1-17 requirement 4 only asks the UI to show the time—it does not freeze the sub-100 ms UI wording. Showing `"< 0.1 s"` for `ms < 100` in `Transcript.tsx` only (keeping `elapsed_ms` unchanged in protocol/store/cache/JSONL and leaving Markdown export as-is) fits the contract as a display-only change; no contract amendment is needed (contrary to the handoff's Open Question).
  - **Rework stance:** Not a rework finding. `"0.0 s"` matches the Markdown export's truncation to tenths (`crates/atrium-core/src/history/export.rs:901-905`) and is contract-compliant. That said, `"< 0.1 s"` for `ms < 100` is clearer in the UI (avoids looking like "zero/missing"), so adopting it during rework is a reasonable owner-chosen polish item if desired.

## Pre-existing on `dev` (not rework, D-P012)

- `crates/atrium-agents/src/codex/settings.rs:820-852`: `cli_profile_override` handles `-c` and `-c=` for `profile=...` overrides, but not `--config` / `--config=` (unlike the new `args_set_summary`). A user launching Codex with `--config profile=work` would not have `work` recognized as the active profile for either enforcement inspection or `model_reasoning_summary`.

## What was run

All run locally on macOS in the worktree (read-only; `git status --short` clean before and after):
- `cargo fmt --check`: pass
- `cargo check --workspace --all-targets`: pass
- `cargo clippy -p atrium-agents --all-targets -- -D warnings`: pass
- `cargo test -p atrium-agents --test m2s1_thinking --test claude_golden --test codex_golden --test consistency`: pass (14 + 20 + 7 + 12 = 53 passed, 0 failed, 0 ignored)
- `pnpm --dir app test`: pass (23 test files passed, 5 skipped; 392 passed, 42 todo from other tasks)
- `pnpm --dir app typecheck`: pass
- PR #39 CI status observed at review time: `checks (linux)` completed (`success`); `checks (macos)` still `in_progress`.

## What could not be checked

- Local Linux builds and tests (not run here; CI `checks (linux)` passed on this commit).
- Live Claude Code and Codex recordings (require real accounts; known open, covered by `synthetic-*` fixtures for now).
- Full `cargo test` suites for crates outside `atrium-agents` (only `cargo check --workspace --all-targets` was run for the rest of the workspace).
- Interactive screen-reader / real WebView keyboard focus traversal (verified via DOM/ARIA inspection, CSS rules, tests, and static screenshots).
