# thinking-time-only (live)

- Recording: `live`, `cargo run -p atrium-agents --example claude-record -- thinking-time-only`, on the M1 contract (revision 3) shapes.
- CLI: 2.1.308 (Claude Code), model `haiku`, permission policy `Ask`, `--setting-sources` empty (no user, project or local settings), no managed settings read, `--permission-prompt-tool stdio`, one `PreToolUse` hook callback registered through `initialize`.
- Prompt(s): "Without using any tools, work out how many times the digit 7 is written in the whole numbers from 1 to 200. Think it through, then answer with just the number."
- Gate: allow everything.
- Covers: Thinking with no text (`--thinking-display omitted`): only its time can be shown.
- Spawn to `SessionStarted`: 2277 ms.
- Events: 13 (0 unmapped). Counts: {"context_updated": 1, "message_completed": 3, "message_delta": 2, "quota_updated": 1, "session_ended": 1, "session_started": 1, "turn_completed": 1, "turn_started": 1, "usage": 2}
- Deltas merged because a sanitized value spanned several of them: 0 block(s).
- Trimmed before sanitizing: the `initialize` response's `commands`, `agents`, `models` and `account` (personal and bulky) and the `system/init` lists of slash commands, skills, plugins and agents, and machine paths (`memory_paths`, scratchpad, socket, transcript and output files). Nothing the normalizer reads.
