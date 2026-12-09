<!-- Reviewer: GPT-6.1 Sol via codex exec, read-only. Round 3 = agent/opus/M2S1-01-orchestrator-spike 7544ee9..fbdab45. 2026-12-08. -->

# M2S1-01 review, round 3 (Codex)

## Verdict

**request changes**. Both round 2 findings are fixed, and the offline results reproduce exactly. One gap remains: the prescribed fresh-replay acceptance cannot evaluate the program rules required by the main proposed workflow, so it cannot validate that route’s actual ask rate.

## Findings

### 1. Major — Fresh-replay acceptance omits the required thread rules

- **Where:** `spikes/m2s1-orchestrator/src/bin/replay.rs` (`main`, gate construction, `d223()`); `docs/spikes/M2S1-01-orchestrator.md`, “Acceptance for go” and §3c.
- **Problem:** Replay constructs gates with an empty rules source and has no `--rules` option. Its acceptance checks recorded calls under those rule-free gates. Yet the main route requires D-224 program rules, including the pinned scratch script. Fresh commands such as `cargo test` and `python3 <scratch>/run.py` therefore still count as asks in the prescribed acceptance run, even when the configured thread would allow them. L4–L6 remain explicitly assumed forecasts; the acceptance command cannot validate their central assumption.
- **Fix:** Add rule-aware replay acceptance using the configured thread rules through the real gate, preserving D-223 for uncovered Unread parts. Record the selected rules in sanitized replay metadata and update the go command. Verify covered programs allow while pipes, chains, unsupported forms and D-218 still ask.

## Checked and fine

- Replayed the recorded sample: **every JSON field matches committed `replay-r3.json`**, with expected exit **1** and baseline median **148.5 asks/h**.
- Ran `export_evidence.py` with writes intercepted in memory: all **seven files match exactly**.
- Ran `check_acceptance.py` without creating files: recorded failure, synthetic success and all three inconclusive variants produce the expected results; Rust and Python agree.
- Both committed program-probe sets reproduce the documented rule coverage and limitations. They test rev 4 behavior retained by D-224; the report correctly distinguishes this from implementing D-223.
- **47.3 / 25.1 / 10.1 asks/h** reproduce as conditional forecasts. Command rewrites, pinned-script authorization and the optimistic final bound are disclosed.
- Background-completion timelines and subagent gate verdicts support the three experimental answers. Preset stand-ins, capped activity estimates and seven-block percentile method are explained.
- D-223 adds **47 baseline FullAccess asks**, moving its median from **145.1 to 148.5/h**; its larger effect is on workflow forecasts.
- The approval-hang reproduction is convincing. Adapter request clearing, background turn handling and daemon approval expiry are appropriate fix locations.
- The change list now has **15 items**. Ownership distinguishes M2S1-16, contract amendments and driver decisions. The median target is a reasonable provisional usability bar; delayed acceptance now requires exercising and redeeming the request.
- No privacy leaks found. No production code changed; the spike remains outside root workspace tests.
- Review stayed read-only; no live Claude sessions started.

## Round 2 findings

1. **Fixed** — D-224 explicitly authorizes the program-rule exception; the report updates ownership, forecasts and prerequisites.
2. **Fixed** — Delayed acceptance requires an identified worker approval across an intervening turn completion, redemption of that same request and worker completion; unexercised variants cannot pass.