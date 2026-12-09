# Handoff: M2S1-01-orchestrator-spike

Worker: Claude Opus 5.5, a Claude Code subagent on rodrigo's machine. Branch `agent/opus/M2S1-01-orchestrator-spike`.

## Done
- Report `docs/spikes/M2S1-01-orchestrator.md`, with `## Verdict` first. **No-go today; go after the listed must-items and three driver decisions.** It ends with a 14-item change list, with paths and a suggested owner (M2S1-16, CR or driver).
- Spike crate `spikes/m2s1-orchestrator/`, with its own `[workspace]`, so it is not in `cargo test --workspace`:
  - `live`: real `claude -p` through `ClaudeAdapter` and the real rev 4 `SessionGate`;
  - `replay`: transcript replay through the gate, aggregates only;
  - `probe`: hand-written calls through the gate;
  - `probes/*.jsonl`: synthetic inputs.
- Live runs on Claude Code 2.1.340, sonnet: `sub` × {normal, trusted, full}, `bg full`, `bg-next full`, `bg normal --approve-delay 25`.

## Key findings
- Background completions reach an idle session on their own (about 20 ms after the work ends). Subagent calls use the same hook path and carry `agent_id`/`agent_type`, which the adapter drops.
- **Bug:** a background worker's pending approval is dropped, without an answer to the CLI, when any orchestrator turn ends. The worker hangs. Change 1 in the report.
- Asks per active hour for the whole thread, median: 159 (rev 4 Normal), 149 (S1 Trusted, derived), 145 (FullAccess). D-218 alone causes 72% of them.

## Not done / limits
- Only one orchestrator session exists on this machine, so the rates come from 7 work blocks of it plus 6 subagent transcripts.
- S1 is not implemented: Normal and Trusted are rev 4 stand-ins plus derived columns, as the report explains.
- No daemon was started. The gate ran in-process, with the daemon's ledger calls copied (`resolve` before `ResolveApproval`, `expire_turn` on `TurnCompleted`).

## Gotchas
- **Usage limit.** The first live run hit it (HTTP 429 in a subagent). The normalizer reported the turn `failed`, and the run was discarded.
- **CLI version.** The CLI updated itself (2.1.339 → 2.1.340) mid-spike. Adapter sessions report `partial` (`untested_version`).
- **Leftovers.** The CLI wrote transcripts of the inner sessions to `~/.claude/projects/-home-rodrigo--t-spike01-live-*` (deleted in round 2). Scratch and build output are in `/home/rodrigo/.t-spike01/`. No processes are left running.

## For verification
Nothing to run for the Definition of Done: no production code changed. To rebuild the spike:

```
env CARGO_TARGET_DIR=/home/rodrigo/.t-spike01/target CARGO_BUILD_JOBS=8 cargo build --release --manifest-path spikes/m2s1-orchestrator/Cargo.toml
```

## Round 2

Codex round 1 (`docs/agents/reviews/M2S1-01-orchestrator-spike-round1.md`): 4 major + 1 minor, plus the driver's D-223. All five addressed; the report keeps `## Verdict` first.
1. **D-223.** Round 1's numbers stay, labelled pre-D-223 (§3). `replay` derives D-223 (an Unread command line → non-rememberable Ask in every setting) and adds workflow levels L0–L6 (§3b): L0–L1 are measured line by line through the gate, L2–L6 apply a stated assumption per category. Under D-223, S1 Trusted = FullAccess on this sample. Thread median: 148.5/h as recorded, 74/h with round 1's fixes (it forecast 18/h), 67/h with every workflow fix, and 22/h (5/h bound) only if program rules still authorize Unread (program) under D-223, which is new change 15 for the driver. The preset recommendation is now S1 Trusted, and change 11 is rewritten as rules with their measured effect.
2. **Evidence** in `spikes/m2s1-orchestrator/evidence/`: six sanitized live scenarios (timeline, gate calls, approvals, ledger, acceptance) and `replay-r2.json` (aggregates and input-selection metadata), written by `export_evidence.py`, which refuses home paths, emails and token-shaped strings.
3. **Acceptance.**
   - `replay` exits 2 on bad input. It exits 3 with every rate `"unavailable"` below the minimum sample: 3 blocks of ≥ 15 min, 2 active hours, 300 calls, 2 worker transcripts with ≥ 50 calls.
   - `--accept '<preset> + D-218 + D-223'` checks the driver-approved ≤ 20/h median.
   - `live` exits 1 unless every late approval is redeemed and the completion files exist. The recorded `bg-normal-delay25` run fails that check, as it should.
4. **Change 3** is split:
   - 3a: adapter extraction only (`Monitor` → `Command`);
   - 3b: a CR on m1 §5, rev 4 §1/§6 and S1, with a per-tool table. It keeps the too-large and raw hard-deny checks, which `evaluate_none` lacks today. The report gives paths and tests.
5. **p90** is nearest rank, so the highest of 7 blocks; the explanation is fixed. The orchestrator-own rate now uses the thread's block time (p90 65.6 → 62.9 under rev 4 Normal); the thread values are unchanged.

Also: new probes `probes/unread.jsonl` and `probes/tools.jsonl`. The inner-session CLI transcripts (`~/.claude/projects/-home-rodrigo--t-spike01-live-*`) are deleted. No live re-run was needed: the acceptance check was applied to the recorded summaries.

## Round 3

Codex round 2 (`docs/agents/reviews/M2S1-01-orchestrator-spike-round2.md`): 2 majors, both addressed.
1. **D-223 as written.**
   - **Current answer:** a program rule does **not** authorize an Unread line. L4–L6 are now labelled as needing a CR amending D-223, rev 4 §1/§2 and S1.
   - **Change 15** is "driver decision + CR", and the go prerequisites say "a route chosen".
   - **New alternative under unchanged D-223** (`replay` levels C1–C3), with S1 Trusted thread medians:
     - C1, builds/tests/lints/verify scripts as Atrium Checks: 54.2/h;
     - C2, plus the remaining `cd` lines: 38.6/h;
     - C3, speculative, plus no inline scripts at all: 12.1/h;
     - on top of that, about 22 check runs per hour that a person starts (stage 1 gives agents no `RunChecks` tool).
   - **L6** now only allows `cd` lines whose rest L1–L5 allow: 5.0/h, p90 18.8, was 16.6.
   - `evidence/replay-r3.json` replaces `replay-r2.json`; the pre-D-223 data is identical.
2. **Non-vacuous delayed-approval acceptance** (`live.rs` `acceptance`, mirrored in `export_evidence.py`).
   - **Pass:** a worker approval asked after the first parent turn, pending while a turn completed, then that same request redeemed, and the worker completed.
   - **Inconclusive (exit 4):** no such request.
   - **Fail (exit 1):** otherwise.
   - `live check SUMMARY` re-checks a recorded run. `check_acceptance.py` runs 5 variants (fail, pass, 3 inconclusive), and Rust and Python agree. The recorded `bg-normal-delay25` exercised the bug (`req-3`) and fails.

No live re-run.

### Round 3: D-224

The driver amended D-223 with D-224: a prefix or exact rule that names the program covers its Unread (program) part. Change 15 is decided, and L4–L6 hold without a CR.
- **New probes:** `probe … --rules` (new `StaticRules` and `gate_with_rules` in `lib.rs`; `probes/programs*.jsonl`, `probes/rules-*.txt`).
  - **Covered:** `cargo test/check/clippy/build` on a single simple command with `2>&1` or `>/dev/null`.
  - **Not covered:** pipes, `;`/`&&` chains, `env VAR=…`/`VAR=…`, `python3 -I`, and `cargo fmt` whatever the form.
  - **Clear (S1 Trusted allows them without rules):** `scripts/handoff`, `scripts/verify-*.sh` and `pnpm -C app`.
- **Replay change:** L4 no longer covers `cargo fmt` lines (+26 asks). S1 Trusted is now L4 47.3/h, L5 25.1/h and L6 bound 10.1/h (p90 22.1); `evidence/replay-r3.json` is regenerated.
- **Report:** the verdict, the "go" prerequisites and change 11 are updated. A new "Change 15 in detail" gives the rules by program. The pinned scratch script (L5) is flagged as a driver decision, because the rule allows any agent-written code. The Checks route stays as the alternative.

## Round 4

Codex round 3 (`docs/agents/reviews/M2S1-01-orchestrator-spike-round3.md`): one major, fixed. The replay's acceptance used no rules.
- **`replay --rules FILE`** (the same format as `probe --rules`; the shared loader is `lib.rs` `load_rules`) builds the three gates with thread rules through the real gate. D-223 stays derived for uncovered Unread parts. The rules are recorded, sanitized, in `input.thread_rules`, and L4's assumption is switched off.
- **Sample rules** in `spikes/m2s1-orchestrator/rules/orchestrator-thread.rules`: `cargo test/check/clippy/build` and `bash scripts/handoff`; the pinned scratch script is commented out.
- **`tests/rules.rs`** (3 tests, passing): covered programs allow, while pipes, chains, `env`/`VAR=` forms, `cargo fmt`, unnamed programs, `python3 -I` and D-218 lines still ask.
- **Measured L4 on the recorded sample:** the rules cover 0 of 169 program lines, because every recorded build line has a leading assignment, `env`, a pipe or a chain. That gives 67.4/h (= L3), against the 47.3/h forecast, which needs change 11 rule 6's rewrite. Evidence: `evidence/replay-r4-rules.json`.
- **The "go" acceptance command** now passes the thread's rules file.
