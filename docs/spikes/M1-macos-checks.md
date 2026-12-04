# M1 macOS checks: startup, idle memory, streaming, font preload (2026-11-16)

Run by the orchestrator on Pedro's MacBook Air at Pedro's request ("run the macos benchmarks while it runs"). They ran on `dev` at `a688f5c` (M1-13, M1-15 and M1-16 merged), with the `perf` profile, under `/usr/bin/lockf -k /tmp/atrium-gui-measure.lock`.

**The machine was not quiet.** A Gemini 4 Hydrogen fix round (M1-18) was working in another worktree the whole time. The 1-minute load average went from 2.3 at the start to 3.6 after the startup bench, 4.8 after the streaming bench, and 12–14 in the last A/B round. Read every number as an upper bound on a busy machine.

The raw JSON is in the orchestrator's scratchpad (`bench/startup.json`, `bench/ab-*.json`) and is not kept in the repository.

## Startup (`startup_bench.py`, 30 warm launches) — pass

| Phase (ms) | median | p90 | min | max |
|---|---|---|---|---|
| main → first JS | 226.1 | 233.0 | 214.6 | 255.4 |
| first JS → mounted | 65.0 | 66.0 | 63.0 | 67.0 |
| **TTI (main → first paint and input)** | **330.9** | **341.8** | 318.4 | 353.4 |
| spawn → TTI | 338.9 | 351.4 | 325.7 | 411.4 |

Gate: median < 400 ms and p90 < 450 ms. Both pass (`ttiPass: true`). The 2026-11-12 run was median 340 / p90 346.

## Idle memory (one window, 9 launches) — pass

Per-launch median `phys_footprint` is 84.6–91.5 MiB, and the worst sample is 92.9 MiB. No sample went over 150 MB, the gate. The 143.7 MiB outlier from 2026-11-12 didn't come back.

## Streaming (`stream_bench.py --runs 3`; 10 threads, 1000 tokens/s each, 30 s)

| Run | tokens/s | fps | frame p50 / p95 / p99 / max (ms) | long frames | updates dropped |
|---|---|---|---|---|---|
| 1 | 9994 | 60 | 17 / 18 / 19 / 19 | 0 | 0 |
| 2 | 9995 | 60 | 17 / 18 / 19 / 19 | 0 | 0 |
| 3 | 9993 | 59.9 | 17 / 18 / 19 / 61 | 2 (0.1 %) | 4 |

- **About 60 % of frames read "over 16.7 ms" during streaming.** The same window sitting idle before each run reads the same (61–63 %), so this comes from the 1 ms timestamp resolution at 60 Hz, not from streaming. The share over 16.7 ms by more than the 1 ms resolution is 19–21 % while streaming and 12–16 % idle.
- **Long frames (more than 1.5 refresh intervals):** two in run 3, with 31 ms busy on the main thread. The load average was rising at the time. Runs 1 and 2 had none.

## Font preload A/B (D-041): no measurable gain

Interleaved runs: 3 rounds × 10 warm launches each, of the binaries `atrium-head` (no preload) and `atrium-preload`, built from the same tree on 2026-11-15.

| Round (load) | head TTI median / p90 | preload TTI median / p90 |
|---|---|---|
| 1 (4.7–5.4) | 336.5 / 339.7 | 342.0 / 349.8 |
| 2 (5.4–6.3) | 341.1 / 350.7 | 341.0 / 350.3 |
| 3 (13–14) | 355.6 / 447.4 | 334.3 / 343.9 |

- **Rounds 1 and 2 are within ±6 ms of each other.**
- **Round 3's gap comes from the load, not the preload.** Head was measured while the load average jumped to 14, and preload ran after the peak.
- **Conclusion:** on macOS the font preload makes no difference to TTI that this machine can measure. A quiet re-run would only firm this up. **Decision D-102:** Pedro kept it for now, for Linux's gain, and it has landed in `app/index.html`. It can be dropped later if a quiet re-run still shows a gap this small.

# Final M1 macOS benches (2026-12-02)

Run by the orchestrator on Pedro's MacBook Air (Apple M4, 16 GB) on `dev` @ `d3864400` (rev 4 complete, M1-45 to M1-50 merged), `perf` profile, under `/usr/bin/lockf -k /tmp/atrium-gui-measure.lock`, no build or worker running. The raw logs and JSON are in the orchestrator's scratchpad, not in the repository.

**The first GUI run doesn't count.** The Mac was on battery with Low Power Mode on: every startup phase took about twice as long (TTI median 686 ms) and WebKit capped animation frames at 30 fps (33 ms frames even with the window idle). Pedro turned Low Power Mode off and the startup and streaming benches were run again (still on battery). Idle memory and the daemon numbers from the first run stand: idle memory is far below the gate either way, and the daemon is not a GUI process.

## Startup (`startup_bench.py --only tti`, 30 warm launches) — pass
| Phase (ms) | median | p90 | min | max |
|---|---|---|---|---|
| main → first JS | 254.3 | 266.6 | 236.1 | 336.3 |
| first JS → mounted | 69.0 | 70.0 | 68.0 | 74.0 |
| **TTI** | **359.1** | **383.8** | 337.1 | 439.3 |

Gate: median < 400 ms and p90 < 450 ms (`ttiPass: true`). Load average 6.1 at the start, 9.9 at the end (the bench's own `perf` build ran first): read it as an upper bound. 16 Nov: 330.9 / 341.8.

## Idle memory (one window, 9 launches; first run) — pass
Per-launch medians 83.5–89.7 MiB (87.6–94.1 MB); the worst sample 149.6 MiB (156.9 MB, launch 6, one 2 s spike). Gate: every launch's median < 150 MB (10⁶ bytes; `startup_bench.py` converts MiB to MB before comparing). The script prints MiB; MB is given here beside it.

## Streaming (`stream_bench.py --runs 3`; 10 threads × 1000 tokens/s, 30 s)
| Run | tokens/s | fps | frame p50 / p95 / p99 / max (ms) | over 16.7 ms (beyond 1 ms resolution) | long frames (> 1.5 intervals) | web content peak |
|---|---|---|---|---|---|---|
| 1 | 9981 | 59.8 | 17 / 18 / 18 / 99 | 61 % (7.5 %) | 1 (0.1 %) | 531 MiB |
| 2 | 9998 | 60 | 17 / 18 / 18 / 18 | 61.2 % (7.9 %) | 0 | 520 MiB |
| 3 | 9989 | 59.9 | 17 / 18 / 18 / 18 | 61.8 % (7.8 %) | 0 | 538 MiB |

- **WKWebView's rAF timestamps are whole milliseconds here too:** the same window idle before each run reads 64 % "over 16.7 ms" with p50 17. §14 says that where rAF timestamps are whole milliseconds, "over 16.7 ms" reads as a frame over 1.5 × the refresh interval (D-111). **By that reading every run passes** (long frames 0–0.1 % ≤ 1 %, p99 18 ms ≤ 33 ms). Pedro confirmed the reading applies to macOS (D-196). `stream_bench.py` applies that reading only on Linux, so it prints "OVER the gate" on macOS. The 16 Nov run showed the same pattern.
- Same as 16 Nov in substance (60 fps, p99 19 then, 18 now), after rev 4 and everything since.

## Daemon (`examples/perf.rs`, §14) — pass
| Measure | Result | Gate |
|---|---|---|
| Reconnect 1,000 events behind, 20 runs | p95 **6.53 ms** (median 5.26) | p95 < 100 ms |
| Full replay of 100k events | 191–198 ms | reported |
| Idle RSS 60 s after a 3M-token session closed (snapshot included) | median **20.8 MiB** | < 50 MB |
| Peak RSS during the 3M load | 18.1 MiB | reported |

## Tool defects found
- `stream_bench.py` crashes with a `TypeError` on a run with no frames (the first run's run 3, when the screen dimmed): it compares `p99` (None) against the gate before it checks that the run is valid, so it never prints "INVALID".
- `stream_bench.py` applies §14's whole-millisecond reading only on Linux, though macOS's timestamps are whole milliseconds too.

## M1-55's bench scripts on macOS (2026-12-03) — pass, with the pop-out number
Run by the orchestrator on `dev` @ `06720cdc` (M1-53 and M1-54 merged) plus `agent/sonnet/M1-55-gate-app-scripts` @ `83abb749`, perf build, on AC power, Low Power Mode off, under `/usr/bin/lockf -k /tmp/atrium-gui-measure.lock` and `caffeinate -d`. Both scripts now print verdicts by the amended reading (D-111, D-196) and state units; the tool defects above are fixed (M1-55).

**Streaming** (`stream_bench.py --runs 3`): all three runs valid and within the gate.
| Run | tokens/s | fps | frame p50 / p95 / p99 / max (ms) | verdict share: over 1.5 intervals | raw share over 16.7 ms (not the verdict) | app + webviews peak |
|---|---|---|---|---|---|---|
| 1 | 9993 | 60 | 17 / 18 / 18 / 21 | 0.000 % of 1797 | 61.4 % | 649.9 MiB |
| 2 | 9995 | 60 | 17 / 18 / 18 / 28 | 0.056 % of 1796 (1 frame) | 60.7 % | 646.0 MiB |
| 3 | 9997 | 60 | 17 / 18 / 18 / 19 | 0.000 % of 1797 | 60.2 % | 712.6 MiB |

**Startup** (`startup_bench.py --app target/perf/atrium`; 1-minute load 2.25 at start, limit 2.5; the M1-52 writer resumed during the run, load 2.93 at the end):
- **TTI**, 30 warm launches: median **363 ms**, p90 **387 ms** (min 337, max 395). Gate: median < 400 ms and p90 < 450 ms (D-111): pass. Spawn → TTI median 371 ms.
- **Idle memory**, 9 launches: per-launch medians 88.5–92.7 MiB (97.2 MB at worst), worst sample 179.7 MiB (188.4 MB; one 2 s spike). Gate: every launch < 150 MB: pass.
- **One pop-out**, 5 launches (before and after windows 29.3–29.4 s each, none overran): **+36.7 MiB** median (35.8–37.6 MiB) of `phys_footprint` for the app and its WebKit processes; the pop-out is ready 176–183 ms after it's asked for. Reported, not gated (D-028).
