# M2S1-17-thinking handoff

Branch `agent/sonnet/M2S1-17-thinking`. All six requirements of §8 are written, except the live recordings. **No test has been run** (D-123), so the tests, the expected outputs and the synthetic fixtures are unverified. No real `claude` or `codex` session was started. No contract change.

## Done, and where its tests are
Rust tests are in `crates/atrium-agents/tests/m2s1_thinking.rs`, none ignored.

| Req | What | Tests |
| --- | --- | --- |
| 1 | `thinking_display_args` and `THINKING_DISPLAY_VERSIONS` (**empty** until a recording proves a version). An `--thinking-display` in the extra arguments wins. | `claude_flag_only_for_a_cli_that_accepts_it` |
| 2 | `turn/start` carries `summary: "auto"` unless `-c`, a config file or the active profile sets `model_reasoning_summary`. | `codex_sends_summary_auto_unless_the_user_set_one`, the adapter's `turn_params` unit test |
| 3 | `elapsed_ms` in both normalizers (open blocks in `src/timing.rs`). A block with no text is one inline `""` completion with its time. | `claude_thinking_*`, `codex_reasoning_*`, `interleaved_blocks_are_timed_separately`, `a_completion_without_a_start_has_no_time`, `a_stopped_turn_…`, `a_session_that_ends_mid_block_…`, `a_new_incarnation_…`, `two_replays_…`, `reasoning_with_neither_text_nor_time_is_never_emitted` |
| 4 | One "Thinking" row per thought, closed by default, a button only when there is text, the replies' markdown path. Time as `2.4 s`, cut to a tenth as the export does. | `app/src/chat/m2s1_thinking.test.ts` |
| 5 | Synthetic fixtures and recording scenarios. | `live_fixtures_with_and_without_text_for_both_agents` |
| 6 | Expected outputs, listed below. No recorded input changed. | the golden tests, `consistency` |

Two choices of mine in the interface: a running dot while the thought is still open, and an opened text scrolls inside the same height limit as tool output.

## Changes outside what the requirements name
- The `Normalizer` trait now requires `on_input_at(input, at_ms)`; `on_input` passes no time.
- Codex's public `InputTap` now also gets the adapter's observation time: `Fn(&AdapterInput, u64)`. The recorder and the tests that tap were updated.

## Not done: the four live recordings (Pedro)
Until then each case is covered by `fixtures/agents/{claude,codex}/synthetic-thinking-{text,time-only}.{jsonl,events.json,md}`. They are invented, and their `.md` says so. The test uses a live `thinking-*` file as soon as it exists.

Run in `/Users/pedro/atrium-wt/M2S1-17-thinking` (fish). These use your accounts. Replace `YOUR_EMAIL`.

```
env ATRIUM_RECORD_SECRETS=YOUR_EMAIL cargo run -p atrium-agents --example claude-record -- thinking-text
env ATRIUM_RECORD_SECRETS=YOUR_EMAIL cargo run -p atrium-agents --example claude-record -- thinking-time-only
cargo run -p atrium-agents --example codex-record -- thinking-text
cargo run -p atrium-agents --example codex-record -- thinking-time-only
```

**Codex's subscription is paused, so its two may stay synthetic**, as §8.5 allows.

**Scrubbing** happens while recording. Then read the new files; this should print nothing private:

```
grep -nE '/Users/|@' fixtures/agents/claude/thinking-* fixtures/agents/codex/thinking-*
```

- Codex, to scrub one again offline: `cargo run -p atrium-agents --example codex-record -- --resanitize thinking-text`.
- **Don't run `claude-record --resanitize` on the repository folder:** it rewrites every recording there, and recorded inputs must stay byte-identical. Record again instead.
- The Codex recorder scrubs the home folder, user name and scratch path, not your e-mail: check for it by eye.

**Read them with:**

```
cargo test -p atrium-agents --test m2s1_thinking live_fixtures
cargo test -p atrium-agents --test consistency
```

**What the Claude recording must show (requirement 1):** `thinking-text` starts a session (no "unknown option" error) and its `thinking_delta` records have non-empty `thinking`. Then add the exact version number from its `.md` (for example `"2.1.308"`) to `THINKING_DISPLAY_VERSIONS` in `src/claude/adapter.rs`.

Unverified about the recordings:
- `thinking-time-only` for Claude passes `--thinking-display omitted`. If the CLI refuses that value, remove the two `extra_args` lines of the scenario and record while the version list is empty.
- The Claude scenarios use `haiku`. If a run has no thinking block, the test fails: record again, or change the scenario's model.
- If your Codex config sets `model_reasoning_summary`, `thinking-text` records with that value instead of `auto`.

## Changed expected outputs (requirement 6)
Computed by script from the recorded times, **not by running the normalizers**: check any golden failure against this first. Each gained textless reasoning completions with `elapsed_ms`; `quota-usage` only gained `elapsed_ms` on one existing completion.

- `fixtures/agents/claude/*.events.json` (8): `gate-deny`, `gate-deny-edit`, `gate-deny-exec`, `gate-deny-fetch`, `gate-deny-fullaccess`, `gate-deny-mcp`, `gate-deny-subagent`, `mcp-allow`.
- `fixtures/agents/codex/*.events.json` (12): `approval-allow`, `approval-deny`, `gate-deny`, `gate-deny-execute`, `interrupt`, `question--default-mode`, `tool-read`, `x1-edit`, `x1-grant-root`, `x1-move`, `x1-read`, `x1-search`.
- `fixtures/agents/codex/handmade/quota-usage.events.json`.

## Screenshots (verification task), light and dark
`app/src/chat-shots.ts` isn't an owned path, so no seed was added there. States:
1. Closed (text and time).
2. Open with text.
3. Time only (no chevron).
4. No time (text, "Thinking" without a number).

## Run here
- `cargo fmt -p atrium-agents`, `cargo check -p atrium-agents --all-targets`: pass.
- `pnpm typecheck` in `app/`: pass. `pnpm install --frozen-lockfile --offline` failed (a package wasn't in the local store); pnpm's own install before the script then fetched the locked packages. No lockfile change.

## Verification to run
```
cargo test -p atrium-agents
cargo clippy -p atrium-agents --all-targets -- -D warnings
cargo check --workspace --all-targets
pnpm --dir app test
pnpm --dir app typecheck
```

## Open question
In the recordings made so far, Codex (summaries off) starts and completes a reasoning item within 0 to 34 ms. The observed time is what §3.4 defines, so the interface can show "Thinking 0.0 s". The `thinking-time-only` live recording will show whether the current CLI still does that. Changing it means changing the contract.
