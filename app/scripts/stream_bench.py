#!/usr/bin/env python3
"""The streaming run of contract §14, with the synthetic agent (M1-09b DoD).

    python3 app/scripts/stream_bench.py [--runs 3] [--debug]

Builds the app and the daemon with the workspace's `perf` profile (optimized like `release`,
with debug assertions on; `--debug` uses the debug ones, for trying the script). Not
`--release`: a release build ignores ATRIUM_HOME and a release daemon refuses every app until
packaging gives it the app's identity (see startup_bench.py). Then, `--runs` times, each in a
throwaway ATRIUM_HOME: starts the app with
ATRIUM_BENCH=stream (app/src/stream-bench.ts), which starts 10 synthetic threads at
1,000 tokens/s each for 30 s, one token per event, shows one and holds the models of all ten.

Per run it prints the app's frame statistics (requestAnimationFrame deltas: WebKitGTK gives a
page no presentation timestamps) against the gate (at most 1 % of frames late, p99 at most
33 ms). rAF timestamps are whole milliseconds, so on both platforms (D-111, D-196) "late" means
over 1.5 refresh intervals, not over 16.7 ms; the raw share over 16.7 ms is printed beside it,
labelled, and isn't the verdict. A run that isn't valid (window hidden, no frames) prints
INVALID with the reason and no verdict. The share is computed from the frame counts, not from
the app's rounded percentage. It also prints the peak memory while it ran, sampled at 1 Hz:
the web content process, and the app with all its webview processes (D-040's private PSS on
Linux, from `linuxmem.py`, with the GPU memory peak beside it; `phys_footprint` on macOS).

The window must stay visible and uncovered: a hidden window gets no animation frames, and such
a run is reported as invalid. Run it on the machine's own desktop session.
"""

import argparse
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time

import linuxmem
import startup_bench
from startup_bench import LINUX, ROOT, footprint_mib, reports, stop_daemon, webkit_pids

TIMEOUT_S = 180
# Contract §14 as amended (D-111, D-196): rAF timestamps are whole milliseconds on both platforms,
# so "over 16.7 ms" counts frames over 1.5 refresh intervals (the app's `longFramesPct`).
GATE_LATE_PCT = 1.0
GATE_P99_MS = 33


def invalid_reason(report: dict) -> str | None:
    """Why a run measured nothing usable (None if it is valid). Checked before any verdict."""
    if report.get("hidden"):
        return "the window was hidden"
    if report.get("hiddenDuring"):
        return "the window was hidden during the run"
    if not report.get("frames"):
        return "no animation frames were recorded"
    frame = report.get("frameMs") or {}
    if frame.get("p99") is None or report.get("longFrames") is None:
        return "the frame statistics are missing"
    return None


def verdict(report: dict) -> dict:
    """The gate's verdict for one run: {"status": "INVALID" | "within" | "OVER", "reason", "latePct"}.
    The late share is computed from the integers (the app's percentage is rounded to 0.1, so
    1.003 % would read 1.0 and pass)."""
    reason = invalid_reason(report)
    if reason:
        return {"status": "INVALID", "reason": reason, "latePct": None}
    late_pct = 100 * report["longFrames"] / report["frames"]
    within = late_pct <= GATE_LATE_PCT and report["frameMs"]["p99"] <= GATE_P99_MS
    return {"status": "within" if within else "OVER", "reason": None, "latePct": late_pct}


def command_of(pid: int) -> str:
    return subprocess.run(["ps", "-o", "command=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()


def one_run(app_path: pathlib.Path, run: int, mode: str = "stream") -> dict:
    home = pathlib.Path(tempfile.mkdtemp(prefix="atrium-stream-", dir="/tmp"))
    home.chmod(0o700)
    log = home / "app.log"
    before = webkit_pids() if not LINUX else set()
    app, _ = startup_bench.launch(app_path, home, mode, log, {})
    peak_web = peak_total = peak_gpu = 0.0
    samples = 0
    try:
        deadline = time.monotonic() + TIMEOUT_S
        report = None
        while report is None:
            if time.monotonic() > deadline:
                raise SystemExit(f"timed out; see {log}")
            if app.poll() is not None:
                raise SystemExit(f"the app exited without a report; see {log}")
            tick = time.monotonic()
            if LINUX:
                # D-040's private PSS (linuxmem.py): the web process, and the app's whole tree.
                sample = linuxmem.sample(app.pid)
                peak_web = max(peak_web, linuxmem.mib(sample["roles"].get("web", {}).get("private_pss", 0)))
                peak_total = max(peak_total, linuxmem.mib(sample["total"]["private_pss"]))
                peak_gpu = max(peak_gpu, linuxmem.mib(sample["gpu"]["resident"]) if sample["gpu"] else 0.0)
            else:
                ours = sorted(webkit_pids() - before)
                web = [footprint_mib(pid) or 0.0 for pid in ours if "WebContent" in command_of(pid)]
                rest = [footprint_mib(pid) or 0.0 for pid in [app.pid, *ours]]
                peak_web = max(peak_web, max(web, default=0.0))
                peak_total = max(peak_total, sum(rest))
            samples += 1
            time.sleep(max(0.0, 1.0 - (time.monotonic() - tick)))
            report = next((r for r in reports(log) if r.get("kind") == "stream"), None)
    except SystemExit:
        # Say why before the folder goes: the log is the only record of a failed run.
        print(f"run {run} failed; the end of its log:\n{log.read_text(errors='replace')[-3000:]}")
        raise
    finally:
        app.kill()
        app.wait()
        stop_daemon(home)
        shutil.rmtree(home, ignore_errors=True)
    report["run"] = run
    report["peakWebContentMiB"] = round(peak_web, 1)
    report["peakAppAndWebviewsMiB"] = round(peak_total, 1)
    report["peakGpuResidentMiB"] = round(peak_gpu, 1) if LINUX else None
    report["memorySamples"] = samples
    return report


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--debug", action="store_true")
    # Diagnosis only, not the §14 run: "stream-one" holds only the shown thread.
    parser.add_argument("--mode", choices=["stream", "stream-one"], default="stream")
    args = parser.parse_args()
    profile = "debug" if args.debug else "perf"
    subprocess.run(["pnpm", "build"], cwd=ROOT / "app", check=True, stdout=subprocess.DEVNULL)
    subprocess.run(
        ["cargo", "build", *([] if args.debug else ["--profile", "perf"]), "-p", "atrium-app", "--features", "custom-protocol", "-p", "atrium-daemon"],
        cwd=ROOT, check=True,
    )
    app_path = ROOT / "target" / profile / "atrium"
    kind = "phys_footprint" if not LINUX else "private PSS, D-040"
    reports = []
    invalid_runs = 0
    for run in range(1, args.runs + 1):
        report = one_run(app_path, run, args.mode)
        reports.append(report)
        frame = report.get("frameMs") or {}
        result = verdict(report)
        gpu = f", GPU resident peak {report['peakGpuResidentMiB']} MiB" if LINUX else ""
        memory = (f"web content peak {report['peakWebContentMiB']} MiB, app and webviews peak "
                  f"{report['peakAppAndWebviewsMiB']} MiB ({kind}){gpu}")
        if result["status"] == "INVALID":
            # No verdict from a run that didn't measure a visible window (and nothing here may crash).
            print(f"run {run}: INVALID: {result['reason']}; no verdict. {memory}")
            invalid_runs += 1
        else:
            late_pct = f"{result['latePct']:.3f}"
            print(f"run {run}: {report['tokensPerSecond']} tokens/s over {report['seconds']} s, {report['fps']} fps, "
                  f"frame p50 {frame['p50']} / p95 {frame['p95']} / p99 {frame['p99']} / max {frame['max']} ms, "
                  f"verdict share: {late_pct} % of {report['frames']} frames over 1.5 refresh intervals "
                  f"({report['longFrames']} frames; {report['droppedFrames']} updates dropped; gate {GATE_LATE_PCT} % and p99 {GATE_P99_MS} ms), "
                  f"raw share, not the verdict: {report['overGateFramePct']} % over 16.7 ms "
                  f"({report.get('overGateBeyondResolutionPct')} % over it by more than the 1 ms timestamp resolution), "
                  f"{memory}"
                  f"  -> {result['status']} the gate")
        print(f"        main-thread work while streaming: {json.dumps(report.get('work', {}))}")
        print(f"        frames: {json.dumps(report.get('frameWork', {}))}")
        print(f"        the same window idle, before the run: {json.dumps(report.get('idleFrames', {}))}")
        time.sleep(2)
    if invalid_runs:
        print(f"{invalid_runs} of {args.runs} runs were INVALID; run again with the window visible and uncovered")
    print(json.dumps({"kind": "stream-bench", "profile": profile, "memory": kind, "invalidRuns": invalid_runs, "runs": reports}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
