# M2S1-17-thinking review (round 2)

- **Verdict:** rework
- **Commits reviewed:** `be4ecbde..d3207e46` (rework for round 1 + `< 0.1 s` display) and `d3207e46..c1f33901` (live Claude recordings + `THINKING_DISPLAY_VERSIONS = &["2.1.308"]`), branch `agent/sonnet/M2S1-17-thinking`, PR #39, issue #6
- **Reviewer:** Gemini 4 Neon `high`, read-only, with light/dark round-2 screenshots (D-P013)

## Round 1 findings status

1. **Closed** — `app/src/chat/transcript.ts:374-378` invalidates `this.structure` on first visible reasoning text; tested in `app/src/chat/m2s1_thinking.test.ts:125-132`.
2. **Closed** — `crates/atrium-agents/src/claude/adapter.rs:719-767` uses exact `--thinking-display` / `--thinking-display=` matching; covered by unit test `the_launch_asks_for_thinking_unless_the_caller_chose_a_display` and fake-CLI test `claude_launch_keeps_the_display_the_caller_chose` (updated in `c1f33901` to cover both listed `2.1.308` and unlisted `9.9.9` plus override); handoff table updated.
3. **Closed** — `crates/atrium-agents/src/codex/settings.rs:793-799` restricts `<name>.config.toml` lookup to plain single-component filenames; unit tests cover both valid profile files and traversal rejection (`../outside`, `nested/inner`, absolute path).
4. **Partially closed** — All three round-1 call sites plus Codex's streamed `"reasoning"` branch are fixed, and Claude is now airtight, but Codex's `"agentMessage"` completion path still leaves an open reasoning timer behind (see Finding 1 below).
5. **Closed** — `app/src/ui/Transcript.tsx:88` passes `label="In progress"` to `<Dot tone="running" />`, verified by DOM/ARIA test in `app/src/chat/m2s1_thinking.test.ts:134-144`.
6. **Partially closed** — `check_scrubbed` now runs M1's literal patterns, `Sanitizer::is_clean` on `.jsonl` and `.events.json`, and Claude `init` redaction checks, with negative tests in `a_fixture_with_private_data_is_refused`. However, it misses non-`@icloud.com` email addresses, Claude's hyphen-encoded home paths (`-Users-` / `-home-`), and the `.md` provenance file (see Finding 2 below).
7. **Closed** — Absolute home path removed from `docs/agents/handoffs/M2S1-17-thinking.md`; no personal paths remain in branch files.
8. **Closed** — `crates/atrium-agents/src/codex/adapter.rs:572-608,813-814` inspects Codex settings once via `inspect_launch`.

## Findings

1. **[Minor] `crates/atrium-agents/src/codex/normalizer.rs:1032-1047,1701-1709` and `crates/atrium-agents/tests/m2s1_thinking.rs:804-827` — Codex `agentMessage` completion of a reused reasoning id emits a duplicate `MessageCompleted`.**
   - **Why:** In `CodexNormalizer::item_completed`, the `"agentMessage"` arm inserts `id` into `self.done_msgs` and emits `MessageCompleted` (`kind: Assistant`, `elapsed_ms: None`), without calling `self.reasoning.take(&id, self.now)`. If a prior `item/started` (`type: "reasoning"`) registered `id` in `self.reasoning`, `id` stays in `self.reasoning` until turn/session end, when `close_messages` (`1701-1709`) drains `self.reasoning` without checking the return value of `self.done_msgs.insert(id.clone())` and emits a second `MessageCompleted` (`kind: Reasoning`, `Inline("")`, `elapsed_ms: Some(...)`) for the same `message_id`. This contradicts the handoff's statement ("The block is still taken, so one id never completes twice") and leaves the Codex counterpart to Claude's `"a text record"` test case uncovered in `only_reasoning_completions_carry_a_time`.
   - **Fix:** In `codex/normalizer.rs`, call `let _ = self.reasoning.take(&id, self.now);` in the `"agentMessage"` arm of `item_completed` (after `done_msgs.insert`), and guard the drain loop in `close_messages` with `if !self.done_msgs.insert(id.clone()) { continue; }`. Add an `"an agentMessage item"` case (`item_started("r1")` followed by `item/completed` with `type: "agentMessage", id: "r1", text: "hi"`) to `codex` in `only_reasoning_completions_carry_a_time`.

2. **[Minor] `crates/atrium-agents/tests/m2s1_thinking.rs:940-977` — `check_scrubbed` misses non-`@icloud.com` emails, hyphen-encoded home paths, and `.md` provenance files.**
   - **Why:** Reviewing whether `check_scrubbed` catches private data in live recordings:
     - **Home path:** Catches unescaped `/Users/`, `/home/`, `/private/tmp/` on any machine, and `$HOME` (raw or escaped) via `Sanitizer::is_clean` when both `HOME` and `USER` are set. Misses Claude's hyphen-encoded project directory paths (`-Users-<user>-...` / `-home-<user>-...`, which `claude-record` explicitly adds to its sanitizer via `home.replace('/', "-")`): because they contain no `/` and use `-` (treated as a word character by `fixture::replace_word`), neither the literal list, `$HOME`, nor whole-word `$USER` matches them. Also skips `is_clean` if `HOME` is set while `USER` is unset.
     - **User name:** Catches exact-case, standalone whole-word `$USER` only on a machine whose `$USER` equals the recorder's username (inherent to env-based checking without hardcoding a real username; misses different casing and hyphen/underscore compounds such as `<user>-host`).
     - **Email:** Only checks the hardcoded literal `"@icloud.com"` (plus `<exact-$USER>@...` on the recorder's own machine). Any other email address (for example `alice.smith@gmail.com` or `dev@company.org`) passes `check_scrubbed`—especially risky for future live Codex recordings, because `codex-record` does not scrub email addresses automatically.
     - **Provenance `.md`:** `check_scrubbed` reads only `.jsonl` and `.events.json`, never `.md`, even though `.md` is committed to the public repository.
   - **Fix:** In `check_scrubbed`, also read `path.with_extension("md")`; add `"-Users-"` and `"-home-"` (and `home.replace('/', "-")` when `HOME` is set) to the rejected patterns; run `Sanitizer::new(&home, &user, &[]).is_clean(&text)` whenever either `HOME` or `USER` is non-empty (using `unwrap_or_default()` for each); and reject any email-shaped token (`<local>@<domain>.<tld>` with a dot in the domain, which matches zero strings across all existing `fixtures/agents/`—Codex plugin refs like `browser@openai-bundled` have no dot and diffs use `@@`). Add corresponding negative cases to `a_fixture_with_private_data_is_refused` (a non-iCloud email, a `-Users-someone-proj` encoded path, and a leak in `.md`).

## Specific checks (`be4ecbde..d3207e46` and `d3207e46..c1f33901`)

- **`< 0.1 s` display polish & round-2 screenshots:** `app/src/ui/Transcript.tsx:72-73` renders `< 0.1 s` for `ms < 100` while keeping `elapsedMs` and Markdown export unchanged; tested for `0`, `99`, and `100` ms. Reviewed all 6 round-2 screenshots (`thinking-closed-*`, `thinking-open-*`, `thinking-running-*`, light and dark): the 34 ms thought now renders cleanly as `< 0.1 s` with consistent alignment and contrast.
- **Live Claude recordings (`c1f33901`) privacy audit:** Inspected all 6 files (`fixtures/agents/claude/thinking-{text,time-only}.{jsonl,events.json,md}`) line by line and mechanically diffed every JSON key path against all Claude recordings on `origin/dev`. The only new JSON key is `line.response.response.host_worded_asks` (`true`), matching the handoff. `account.{email,organization,subscriptionType}`, `user_output_styles_dir`, and `messaging_socket_path` are `<redacted>`, `memory_paths` is `{}`, `cwd`/`original_cwd` use `~`, timestamps are UTC (`Z`), and no home paths, usernames, emails, tokens, or local timezones appear.
- **Requirement 1 proof for `2.1.308` and safety for other versions:** `thinking-text.jsonl` (`claude_code_version: "2.1.308"`, `exit: 0`, `is_error: false`) carries `"thinking_display": "summarized"` and streams 17 non-empty `thinking_delta` chunks (171 chars, `elapsed_ms: 672`), proving `2.1.308` accepts `--thinking-display summarized`. `thinking-time-only.jsonl` carries `"thinking_display": "updates"` with empty thinking deltas and normalizes to a single inline `""` reasoning completion (`elapsed_ms: 561`). Both Claude `synthetic-thinking-*` fixtures are removed; Codex stays synthetic per §8.5. `THINKING_DISPLAY_VERSIONS = &["2.1.308"]` uses exact match, so every other version (or `None`) receives no `--thinking-display` flag.
- **Handoff accuracy:** Verified against `c1f33901` (new JSON key check, test count `346 passed, 0 ignored`, deleted synthetic Claude fixtures, Codex synthetic status). The only inaccuracy is the round-1 item 4 claim about Codex never completing one id twice (covered by Finding 1).
- **Owned paths:** All changed files across `merge-base..c1f33901` remain within M2S1-17's owned paths plus brief, D-P013, round-1 review, and handoff. No recorded input `.jsonl` from `dev` was modified.

## What was run

All run locally on macOS (read-only on the worktree; `git status --short` clean at `c1f33901`):
- On a clean `git archive` extract of `d3207e46`: `cargo fmt --check`, `cargo clippy -p atrium-agents --all-targets -- -D warnings`, `cargo test -p atrium-agents --test m2s1_thinking --test claude_golden --test codex_golden --test consistency` (17 + 20 + 7 + 12 = 56 passed, 0 failed, 0 ignored).
- On `c1f33901`:
  - `cargo fmt --check`: pass
  - `cargo clippy -p atrium-agents --all-targets -- -D warnings`: pass
  - `cargo test -p atrium-agents`: pass (346 passed, 0 failed, 0 ignored)
- On `app/` (unchanged between `d3207e46` and `c1f33901`):
  - `pnpm --dir app test`: pass (23 test files passed, 5 skipped; 395 passed, 42 todo)
  - `pnpm --dir app typecheck`: pass
- Mechanical JSON key diff of `thinking-{text,time-only}.jsonl` against `origin/dev:fixtures/agents/claude/*.jsonl`: sole new key is `line.response.response.host_worded_asks`.
- Email-pattern scan across `fixtures/agents/` at `d3207e46`: 0 matches.
- PR #39 CI status observed at review time: both `CI/checks (linux)` and `CI/checks (macos)` still pending.

## What could not be checked

- Local Linux builds and tests (PR #39 CI `checks (linux)` and `checks (macos)` were still pending on `c1f33901`).
- `cargo check --workspace --all-targets` on `c1f33901` (already passed in round 1 and nothing outside `atrium-agents` Rust code changed in `d3207e46..c1f33901`, only `atrium-agents` was built/tested here).
- Live Codex recordings (subscription paused; covered by synthetic fixtures per contract §8.5).
- Interactive screen-reader / real WebView keyboard traversal (verified via DOM/ARIA assertions and static round-2 screenshots).
