# M1-55 review, round 2 (Opus)

Reviewer: Claude Opus 5.5, read-only, on `agent/sonnet/M1-55-gate-app-scripts` @ `83abb749` (the rework `e6b59dd3..83abb749`, and the whole diff from `54a47d1d` again). The orchestrator's verification on a merge with `dev` passed before this review: 19 Python unit tests (`test_stream_bench`, `test_startup_bench`, `test_linuxmem`), `pnpm typecheck`, vitest 383/383, `pnpm build`, the M1 demo 27/27.

**Verdict: approve.** No findings. All six round 1 findings are fixed, and the rework brings in nothing new.

## Round 1 findings, each confirmed fixed
1. **Pop-out baseline overrun (major):**
   - `sample_window` is bounded by wall-clock time (`startup_bench.py:238-250`), so the before window ends about 35 s after `baseline`, before the request at 40 s or later.
   - `window_overran` (`:253-259`) compares the window's end with `at - readyMs`; the app's `epochNow` (`performance.timeOrigin + performance.now()`) and the script's `time.time()` share the epoch clock.
   - An overrun launch prints INVALID with both window durations and is left out of the median. With no valid launch, the cost prints INVALID, and the JSON gets `popoutInvalidLaunches` and `popoutCostMiB: null`.
   - The time bound also makes the idle-memory window match §14's 5–65 s.
2. **Rounded share:** `verdict()` uses `100 * longFrames / frames`, printed with three decimals; `invalid_reason` checks `longFrames`.
3. **Export limit:** every claim matches `redact.rs`'s doc comment; it says "export a chat"; the vitest asserts the wording.
4. **Hooks limit:** the Codex-rule sentence matches `codex/settings.rs` and `codex/normalizer.rs`; the vitest asserts it.
5. **Tests:** `test_stream_bench.py` covers no frames with null p99, hidden, hidden during, missing statistics, within, exactly 1 %, 18 of 1,795 → OVER, p99 33 and 34. `test_startup_bench.py` covers `window_overran` before, at, and after the request. Both import pure code only.
6. **Docstrings:** reflowed; "at every sample", with the time bound and the INVALID rule described.

## Checked and fine (whole diff)
- Only owned paths changed (the two new `test_*.py` are owned).
- `stream_bench`: validity before verdict, no crashing INVALID path, the D-111/D-196 reading on both platforms, the raw share labelled.
- `startup_bench`: per-platform gates (150 MB macOS, 165 MB private PSS Linux), TTI a gate on both, the load check after the build, macOS `ps` flags, units on every number.
- Pop-out on macOS in the default `--only`; cost reported, not gated (D-028).
- The handoff matches the commits.

Process note from the reviewer: the worker ran the Python unit tests. The orchestrator's round 1 rework message allowed that (pure-function tests only), and the orchestrator re-ran them.

## Still open before merge
The DoD's macOS bench runs (`stream_bench.py --runs 3`, `startup_bench.py` with the pop-out), by the orchestrator, then the driver's go to merge.
