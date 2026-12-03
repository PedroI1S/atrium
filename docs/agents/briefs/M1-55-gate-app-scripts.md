# M1-55-gate-app-scripts: Settings → Security limits and the bench scripts

Model: Claude Sonnet 5.5, as a Claude Code subagent on Pedro's plan · Reviewer: Claude Opus 5.5, read-only (D-200)
Go: D-200 · Dispatch: needs Pedro's go · Branch: `agent/sonnet/M1-55-gate-app-scripts`, from `dev` · Worktree: `../atrium-wt/M1-55-gate-app-scripts`

## Background
The M1 gate's reviews are `docs/agents/reviews/M1-gate-argon.md` (security, Neon) and `M1-gate-astra.md` (architecture, Opus); the merged list is `M1-gate-findings.md`. This task fixes m6 (Neon 12) and m13 (Opus 4.2), and adds a macOS pop-out mode to `startup_bench.py` (part of Opus 4.1 that D-200 keeps: the Linux reruns are waived, the macOS pop-out number isn't).

Also read: contract `m1.md` §14 (performance), D-028 (pop-out cost is measured, not capped), D-040, D-041, D-111 (the Linux gates: idle memory < 165 MB private PSS, TTI a gate on Linux with the macOS statistic, the whole-millisecond frame reading), D-196 (that reading applies to macOS too), and `docs/spikes/M1-macos-checks.md`'s last section.

## Goal
### m6: two more known limits in Settings → Security (Neon 12)
`app/src/ui/Security.tsx` `LIMITS` lists git config, same-user and no isolation. Add two entries, in the same plain style:
- **Exports hide secrets on a best-effort basis:** export redaction (`crates/atrium-core/src/history/redact.rs`) catches recognised token shapes and values next to key names, not every secret (a password written in prose, or an encoded one). Read `redact.rs`'s own doc comment and say only what it says.
- **The agent's own hooks, plugins and rules run outside Atrium's checks** (D-017): Atrium leaves a CLI's own hooks, plugins and Codex `.rules` on, and they can run before a call or change it. The session's enforcement details name the ones Atrium found.

Update the vitest that lists the limits, and the M1 demo's check 12b (`app/src/m1-demo.ts`) if it asserts the exact list of limit ids.

### m13: the bench scripts follow §14 as amended (Opus 4.2)
`app/scripts/stream_bench.py`:
- Apply D-111 and D-196's reading on **both** platforms: where rAF timestamps are whole milliseconds, "over 16.7 ms" counts frames over 1.5 × the refresh interval. The verdict uses that share (≤ 1 %) and p99 ≤ 33 ms. Keep printing the raw share beside it, labelled.
- Check that a run is valid (window visible, frames > 0) **before** computing the verdict; an invalid run prints "INVALID" with the reason and never crashes (today `p99` is `None` and the comparison raises `TypeError`).

`app/scripts/startup_bench.py`:
- Per-platform gates: idle memory < 150 MB on macOS, < 165 MB private PSS on Linux (D-111); TTI is a gate on both (D-111), so drop "a goal on Linux" from the docstring and the output.
- Before measuring, read the 1-minute load average; above 2.5, refuse to start with a clear message unless `--ignore-load` is given, and print the load in the result either way.
- State units explicitly in every printed number (MiB or MB, as computed; Opus 4.3).

### The macOS pop-out mode
- `startup_bench.py`'s `popout` step runs only on Linux today. Make it run on macOS too, measuring `phys_footprint` of the app and its WebKit processes the same way the macOS idle-memory step does, and include it in macOS's default `--only` list.
- The cost of one pop-out is the difference of the two medians per launch, reported, not gated (D-028).
- The orchestrator runs it on macOS afterwards; you don't.

## Owned paths
- `app/src/ui/Security.tsx` and its tests, `app/src/m1-demo.ts` (check 12b only, if needed).
- `app/scripts/stream_bench.py`, `app/scripts/startup_bench.py`, and their tests if any (`app/scripts/test_*.py`).
- The handoff `docs/agents/handoffs/M1-55-gate-app-scripts.md`.
- **Not yours:** everything else. If a change outside these paths is needed, say so in the handoff.

## Rules
- Follow `docs/agents/README.md`. Under D-123 you may run `pnpm typecheck` in `app/` and `python3 -m py_compile` on the scripts; nothing else. **Don't run the app, the benches or vitest:** the orchestrator verifies and measures.
- Never put test data in shell heredocs.
- Commit after each item; if you stop early, commit and write a partial handoff.

## Handoff
For each item: what changed, the commits, and the tests. List for the orchestrator the exact commands to run, including the macOS pop-out run.

## Definition of Done (the orchestrator's verification)
- [ ] The app's typecheck, vitest and build clean; the M1 demo 27/27.
- [ ] `stream_bench.py --runs 3` and `startup_bench.py` run on macOS and print verdicts by the amended reading, with a pop-out number.
- [ ] Opus's review: approve with no findings (D-120).
