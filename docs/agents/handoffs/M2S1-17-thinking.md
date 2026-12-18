# M2S1-17-thinking handoff

Branch `agent/sonnet/M2S1-17-thinking`. All six requirements of §8 are done; Codex's two fixtures are synthetic. Results are under "Verification". No contract change.

## Done, and where its tests are
Rust tests are in `crates/atrium-agents/tests/m2s1_thinking.rs`, none ignored.

| Req | What | Tests |
| --- | --- | --- |
| 1 | `thinking_display_args` and `THINKING_DISPLAY_VERSIONS` (`2.1.308`, proven by the live `thinking-text` recording). An `--thinking-display` (or `--thinking-display=…`) in the extra arguments wins. | `claude_flag_only_for_a_cli_that_accepts_it` (the version rule only), `the_launch_asks_for_thinking_unless_the_caller_chose_a_display` in `src/claude/adapter.rs` (wiring and the caller's choice), `claude_launch_keeps_the_display_the_caller_chose` (fake CLI) |
| 2 | `turn/start` carries `summary: "auto"` unless `-c`, a config file or the active profile sets `model_reasoning_summary`. | `codex_sends_summary_auto_unless_the_user_set_one`, the adapter's `turn_params` unit test |
| 3 | `elapsed_ms` in both normalizers (open blocks in `src/timing.rs`). A block with no text is one inline `""` completion with its time. | `claude_thinking_*`, `codex_reasoning_*`, `interleaved_blocks_are_timed_separately`, `a_completion_without_a_start_has_no_time`, `a_stopped_turn_…`, `a_session_that_ends_mid_block_…`, `a_new_incarnation_…`, `two_replays_…`, `reasoning_with_neither_text_nor_time_is_never_emitted` |
| 4 | One "Thinking" row per thought, closed by default, a button only when there is text, the replies' markdown path. Time as `2.4 s`, cut to a tenth as the export does; under 100 ms the screen says `< 0.1 s`. | `app/src/chat/m2s1_thinking.test.ts` |
| 5 | Live Claude fixtures, synthetic Codex ones, and the recording scenarios. | `live_fixtures_with_and_without_text_for_both_agents` |
| 6 | Expected outputs, listed below. No recorded input changed. | the golden tests, `consistency` |

Two choices of mine in the interface: a running dot while the thought is still open, and an opened text scrolls inside the same height limit as tool output.

## Rework round 1 (`docs/agents/reviews/M2S1-17-thinking-round1.md`)
All 8 findings are correct and fixed.

1. **Thought starting with spaces:** the rows are rebuilt at the first visible text. Test: "a thought that starts with only spaces…".
2. **Flag wiring:** exact match of the flag, plus the two new tests in the requirement 1 row. The fake-CLI test covers both a listed and an unlisted version.
3. **Profile name:** `<name>.config.toml` is read only for a plain name. Tests in `src/codex/settings.rs`: `a_profile_file_…`, `a_profile_name_never_reads_outside_…`.
4. **`elapsed_ms`:** only reasoning completions carry it, at the three places named and a fourth (Codex's reasoning-item completion of a streamed reply). The block is still taken, so one id never completes twice. Test: `only_reasoning_completions_carry_a_time`.
5. **Running dot:** labelled "In progress". Test: "the running dot is announced…".
6. **Fixture privacy:** `check_fixture` runs M1's checks first (both path lists together, on the recording and its expected events). Test: `a_fixture_with_private_data_is_refused`.
7. **Home path:** removed from this note.
8. **Codex settings:** inspected once at session start (`inspect_launch`). A refactor, no new test.

Also: `< 0.1 s` under 100 ms, on screen only; `elapsed_ms` and the Markdown export are unchanged. Test: "a time under a tenth of a second…".

## Rework round 2 (`docs/agents/reviews/M2S1-17-thinking-round2.md`)
Both findings are correct and fixed.

1. **Codex completed one id twice:** an agent message that reuses the id of a timed thought now ends that thought, and `close_messages` skips an id that is already done. Two new cases in `only_reasoning_completions_carry_a_time`; the test failed without the fix.
2. **Fixture privacy:** the check also reads the `.md`, refuses any e-mail address and refuses home paths written as folder names (`-Users-…`, `-home-…`). It no longer needs both `HOME` and `USER`. New cases in `a_fixture_with_private_data_is_refused`.

## Changes outside what the requirements name
- The `Normalizer` trait now requires `on_input_at(input, at_ms)`; `on_input` passes no time.
- Codex's public `InputTap` now also gets the adapter's observation time: `Fn(&AdapterInput, u64)`. The recorder and the tests that tap were updated.

## Recordings
**Claude: live**, recorded by Pedro with CLI 2.1.308 and `haiku`: `fixtures/agents/claude/thinking-{text,time-only}.{jsonl,events.json,md}`.

- `thinking-text` started with `--thinking-display summarized` and has non-empty thinking deltas, so `THINKING_DISPLAY_VERSIONS` lists `2.1.308`. A later version needs its own recording before it is listed.
- `thinking-time-only` started with `--thinking-display omitted` and has a time and no text.
- The two Claude `synthetic-thinking-*` fixtures they replace are deleted.
- Private data: every field was compared with the recordings already on `dev`. The only new one is `host_worded_asks: true`.
- **Don't run `claude-record --resanitize` on the repository folder:** it rewrites every recording there, and recorded inputs must stay byte-identical. Record again instead.

**Codex: synthetic.** Its subscription is paused, so it can't produce either case now (§8.5). `fixtures/agents/codex/synthetic-thinking-{text,time-only}.*` are invented, and their `.md` says so. The test uses a live `thinking-*` file as soon as it exists. To record them later:

```
cargo run -p atrium-agents --example codex-record -- thinking-text
cargo run -p atrium-agents --example codex-record -- thinking-time-only
```

- The recorder scrubs the home folder, user name and scratch path, not your e-mail: `live_fixtures` refuses a recording that has one. To scrub one again offline: `cargo run -p atrium-agents --example codex-record -- --resanitize thinking-text`.
- If your Codex config sets `model_reasoning_summary`, `thinking-text` records with that value instead of `auto`.
- Then delete the synthetic ones.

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
- Rework: `cargo test -p atrium-agents --test m2s1_thinking --test claude_golden --test codex_golden --test consistency`: pass (on the synthetic thinking fixtures). The new library tests: pass. `vitest` on `m2s1_thinking.test.ts` and `transcript.test.ts`: 33 pass. Each new test was seen to fail without its fix.
- `pnpm typecheck` in `app/`: pass. `pnpm install --frozen-lockfile --offline` failed (a package wasn't in the local store); pnpm's own install before the script then fetched the locked packages. No lockfile change.

## Verification (D-123), macOS
With the live Claude recordings and `2.1.308` listed: `cargo fmt --check`, `cargo test -p atrium-agents` (346 passed, 0 ignored), `cargo clippy -p atrium-agents --all-targets -- -D warnings` and `cargo check --workspace --all-targets` pass. `pnpm --dir app test` and `pnpm --dir app typecheck` passed on `d3207e46`; nothing in `app/` changed since.

## Open question
In the recordings made so far, Codex (summaries off) starts and completes a reasoning item within 0 to 34 ms. The observed time is what §3.4 defines and what is kept; the interface shows it as "< 0.1 s", which needs no contract change. The Markdown export still writes "0.0 s". A live Codex recording will show whether the current CLI still does that.
