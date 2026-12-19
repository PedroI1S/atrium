# M2S1-04-pty review, round 6

Codex Sol 6.1, independent review of a1183429, 2026-12-15.

**REQUEST CHANGES — one minor finding. No runtime defect found.**

Reviewed HEAD `a1183429ae8ccc5144e37f4dea14e2ac8cb3b157` against `origin/dev` at `c7fc3f9dcb7353ec548e50db6ac84f519a709fe8`, including the brief, handoff rounds 8–10, prior review round 5, D-248, D-256, contract §2/#35, S10/S13 and task requirements.

1. **Minor — EOF documentation still describes Linux behavior as universal.**
   `crates/atrium-host/src/pty.rs:154` says EOF means no process holds the terminal and that surviving background jobs keep output open. `docs/agents/handoffs/M2S1-04-pty.md:242` repeats that invariant. However, `crates/atrium-host/tests/m2s1_pty.rs:1320` now correctly accepts macOS EOF while a background job remains alive. XNU drains and revokes the controlling terminal when its leader exits. ([Kernel source](https://github.com/apple-oss-distributions/xnu/blob/xnu-10002.61.3/bsd/kern/kern_exit.c#L2102-L2110))

   **Fix:** qualify the Linux behavior and document that macOS EOF can occur while session members survive. Align the handoff and test comment at `tests/m2s1_pty.rs:1306`; retain the requirement to observe `wait_exited` and call `close`. This finding is from inspection, not native macOS execution.

The implementation review found no further issues in session identity/caching, signalling authority, reaping, abandoned-scan cancellation, deadlines, descriptor ownership or the macOS zombie fallback. The independent-group fixtures and daemon-loss readiness checks strengthen the regressions without weakening their assertions. D-256’s accepted hidden-fork limit remains excluded from findings.

Checks actually run with four build jobs and the worktree target:

- Formatting and offline, locked host clippy: **passed**.
- Host tests, skipping only the authorized `/usr` ownership case: **156 passed, 8 ignored, 1 filtered**. All 25 PTY and 3 M2 supervisor integration tests passed.
- The skipped case encounters sandbox uid **65534** for `/usr`.

macOS compilation/runtime, Ubuntu CI and manual desktop checks remain with the orchestrator; they are not additional findings. Tracked files remain unchanged. No git writes, external mutations or lingering test children.
The orchestrator also identified a macOS-only test compilation error at supervise.rs:3165 in CI 49696015073.
