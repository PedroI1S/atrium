# M1-55 review, round 1 (Opus)

Reviewer: Claude Opus 5.5, read-only, on `agent/sonnet/M1-55-gate-app-scripts` @ `e6b59dd3` (diff from `54a47d1d`). The orchestrator's verification on a merge with `dev` passed before this review: py_compile, `test_linuxmem`, `pnpm typecheck`, vitest 383/383, `pnpm build`, the M1 demo 27/27. The macOS benches haven't run yet.

**Verdict: request changes** (1 major, 4 minor, 1 nit). Under D-120 all six go back to M1-55 as rework.

## Findings

1. **[major] `app/scripts/startup_bench.py:299-309`, `sample_window` `:236-244`: on macOS the "before" window can run into the pop-out, unchecked.**
   - The app pops the thread out at a fixed `BASELINE_MS = 40_000` after its `baseline` report (`app/src/popout-bench.ts:19,29`). The script sleeps 5 s, then takes 31 samples; `sample_window` counts samples, not seconds, so a slow sample stretches the window.
   - On macOS each sample runs one `ps -axo` (`webkit_pids()`) and one `footprint -p` per process, one after another. The window must fit in about 35 s, so each `footprint` must average under about 0.27 s with four processes. At 0.35 s per process the 31 samples end about 50 s after `baseline`, about 10 s after the pop-out was asked for: the before median rises, the cost reads too small, and nothing says so.
   - **Fix:** bound the window by time (30 s from its start); after the before window, compare the pop-out's request time (`opened["at"] - opened["readyMs"]`, epoch ms, both in the `open` report) with the window's end, and mark the launch INVALID with the reason (out of the median) if the window overran. Optionally run the `footprint` calls in parallel and print each window's actual duration.

2. **[minor] `app/scripts/stream_bench.py:144-145`: the verdict compares a rounded share with the 1 % gate.** `longFramesPct` is `round1(...)` (`app/src/stream-bench.ts:196`), so 1.0–1.05 % reads `1.0` and passes `<= 1.0`. Case: 18 late of 1,795 frames = 1.003 % → "within". **Fix:** `late_pct = 100 * report["longFrames"] / report["frames"]`, and print that.

3. **[minor] `app/src/ui/Security.tsx:195`: the export limit claims more than `redact.rs` does, and uses the wrong noun.**
   - "Credentials in headers and URLs": only `Authorization` / `Cookie` values, `Bearer …`, and the password in `scheme://user:password@host` and `-u user:password` are covered; S3 presigned `X-Amz-Signature=`, Azure SAS `sig=` stay.
   - "AWS … keys": only access key ids (`AKIA…`, `ASIA…`) by shape; the secret key only next to a key name.
   - Users export a *chat* (`ThreadActions.tsx:61`); "session" is the agent process.
   - The first sentence is about 45 words with a nested list.
   - **Fix, for example:** "When you export a chat, Atrium hides the secrets it recognises: tokens with a known shape (GitHub, OpenAI, Anthropic, Slack and others), Authorization and Cookie headers, the password in a user:password@host address, and values next to a name like TOKEN, SECRET or PASSWORD. It doesn't catch every secret. A password written in a sentence, or one that is encoded (base64 or percent-encoding), can stay in the export. Read an export before you share it." Update the vitest string.

4. **[minor] `app/src/ui/Security.tsx:200`: the hooks limit leaves out what `.rules` do.** A Codex `.rules` allow prefix lets the commands it covers run with no approval request, so Atrium is never asked (`codex/settings.rs:17-19`, `codex/normalizer.rs:55-56`; Neon 12). Case: `prefix_rule(pattern=["rm"], decision="allow")` → `rm -rf …` runs unasked. **Fix:** add "A Codex rule can also let a command run without Atrium being asked."

5. **[minor] `app/scripts/`: no test for the crash fix or the verdict.** Workers write code and tests (D-123); `test_linuxmem.py` shows the pattern. **Fix:** move the verdict into a pure `verdict(report)` and add `app/scripts/test_stream_bench.py`: no frames (`frames: 0`, `p99: null`) → INVALID; `hidden` / `hiddenDuring` → INVALID; valid reports → within / OVER from the unrounded share and p99, including the 18-of-1,795 boundary.

6. **[nit] Docstrings.** `stream_bench.py:19` is about 133 characters (the rest wraps at about 95); `startup_bench.py:36` says processes are found again "for each sampling window", but the code looks them up at every sample. **Fix:** reflow; say "at every sample".

## Checked and fine
- Only owned paths changed; demo check 12b uses `includes`, so it needed no change.
- `stream_bench`: validity is checked before any verdict, and no invalid path crashes; the verdict uses the D-111/D-196 reading on both platforms, with the raw share labelled "not the verdict"; a steady 30 fps run still fails on p99.
- `startup_bench`: gates 150 MB (macOS) / 165 MB (Linux), compared unrounded; TTI a gate on both; the load check after the build, exit 2 above 2.5 without `--ignore-load`, load stored; macOS `ps -Ao pcpu=,comm= -r`.
- Pop-out cost: after median minus before median per launch, then median/min/max, reported not gated (D-028), `popoutCostMiB`; the pop-out stage reports are platform-independent.
- Units on every printed number; the hooks limit matches D-017; the handoff matches the code.
