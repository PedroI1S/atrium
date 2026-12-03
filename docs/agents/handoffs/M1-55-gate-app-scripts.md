# Handoff: M1-55-gate-app-scripts

Status: done (all three items written; nothing run except `pnpm typecheck` and `py_compile`, per D-123).

## m6: Settings → Security limits (commit 6c92586b)
- `app/src/ui/Security.tsx`: two new `LIMITS` entries, `export-redaction` (says only what `redact.rs`'s doc comment says: recognised token shapes, credentials by position, values next to key names; not a password in prose or an encoded one) and `agent-own-hooks` (D-017: CLI hooks, plugins and Codex `.rules` stay on and run outside Atrium's checks; the session's enforcement details name the ones found).
- `app/src/ui/security.test.ts`: the limit ids list now has five ids; also asserts both new texts appear.
- `app/src/m1-demo.ts` check 12b uses `includes` on `git-config` and `same-user`, not an exact list, so it is unchanged.

## m13: bench scripts (commits 6c92586b, 2cf3fad4)
- `stream_bench.py`: on both platforms the verdict share is `longFramesPct` (frames over 1.5 refresh intervals) <= 1 % and p99 <= 33 ms; the raw share over 16.7 ms (and the beyond-resolution share) is printed beside it, labelled "raw share, not the verdict". New `invalid_reason()` runs before any verdict (hidden window, hidden during, no frames, missing statistics); an invalid run prints `INVALID: <reason>; no verdict` and doesn't crash; the JSON has `invalidRuns`.
- `startup_bench.py`: `GATE_MB` is 150 on macOS and 165 on Linux (private PSS); TTI is a gate on both (docstring and output no longer say "a goal on Linux"); the 1-minute load average is read after the build, a run above 2.5 exits with code 2 and a message unless `--ignore-load`, and the load is printed and stored (`loadAvg1m`, `loadIgnored`); units (ms, MiB, MB) are in every printed number, including the phase table headers, `mem_line`, the pop-out and breakdown lines. `conditions()` now uses a macOS-compatible `ps` (the GNU `--sort` flag gave empty output there).

## macOS pop-out mode (commit 2cf3fad4)
- `popout` runs on macOS and is in the default `--only` (`tti,memory,popout`). `popout_launches` records the WebKit pids present before launch and, at every 1 Hz sample, looks up the new ones (the pop-out adds processes), summing `phys_footprint` of the app and those. Cost = after median minus before median, per launch; the summary prints the median, min and max, reported not gated (D-028); JSON has `popoutCostMiB`.
- Not verified: it relies on `ATRIUM_BENCH=startup-popout` and its `popout-stage` reports working on macOS (`app/src/popout-bench.ts`); if the pop-out window isn't created there, the run times out at the "open" report.
- Outside owned paths, noticed: `daemons_of`/`stop_daemon` use `/proc` (Linux only); on macOS they fall back to the lock file's pid only. Unchanged.

## For the orchestrator (fish-safe)
- `cd app; and pnpm typecheck; and pnpm vitest run src/ui/security.test.ts`
- the full vitest, `pnpm build`, and the M1 demo (expect 27/27).
- Stream: `/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/stream_bench.py --runs 3`
- Startup incl. pop-out (macOS): `/usr/bin/lockf -k /tmp/atrium-gui-measure.lock python3 app/scripts/startup_bench.py --out /tmp/startup-mac.json` (add `--only popout --popout-launches 5` for the pop-out number alone; `--ignore-load` if the load is above 2.5 after the build).
- Check: an INVALID stream run prints the reason and no verdict (cover the window); a load above 2.5 without `--ignore-load` refuses.

## Round 1 rework (commits 30f1898b, 6f557018, a234ddbd)
1. (major) `startup_bench.py`: `sample_window` is bounded by wall-clock time (30 s), so slow `footprint` calls give fewer samples, not a longer window. After the before window, `window_overran(before_end, opened)` compares its end with the pop-out request time (`opened["at"] - opened["readyMs"]`); an overrun launch prints INVALID with the reason, is stored with an `invalid` key and left out of the median (`popoutInvalidLaunches` in the JSON; no valid launch prints INVALID for the cost). Each launch prints both windows' actual durations. Footprint calls are not parallelised (optional).
2. `stream_bench.py`: the late share is `100 * longFrames / frames`, printed with three decimals.
3. `Security.tsx` export limit: the reviewer's text, checked against `redact.rs` (tokens by shape, Authorization/Cookie, `user:password@host`, key-name values; base64 and percent-encoding are listed there as not caught); says "export a chat"; vitest updated.
4. Hooks limit: added "A Codex rule can also let a command run without Atrium being asked."; vitest updated.
5. Pure `verdict(report)` in `stream_bench.py` with `app/scripts/test_stream_bench.py` (no frames and null p99, hidden, hiddenDuring, missing stats, within/OVER, 18 of 1,795 → OVER, p99 33/34); `window_overran` is tested in `app/scripts/test_startup_bench.py`.
6. Docstrings reflowed; startup_bench says "at every sample".

Run: `cd app/scripts; and python3 -m unittest test_stream_bench test_startup_bench test_linuxmem` (19 tests pass here); `cd app; and pnpm typecheck; and pnpm vitest run src/ui/security.test.ts`. The macOS benches are as listed above.
