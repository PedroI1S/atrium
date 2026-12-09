# M1-60-gate-r2-policy-rules: M1 gate round 2, rules, MCP, Fetch and the Security text (Neon 4, 5, 7, 8, 11)

Model: Claude Opus 5.5, Claude Code subagent on rodrigo's machine · Reviewer: Gemini 4 Neon `xhigh`, read-only (cross-provider)
Go: D-229 (orchestrator under D-226) · Branch: `agent/opus/M1-60-gate-r2-policy-rules`, from `dev` · Worktree: `../atrium-wt/M1-60-gate-r2-policy-rules` · Merges into `dev` after a clean review (D-120)

## Read first
- `docs/agents/reviews/M1-gate-r2-neon.md`: findings **4, 5, 7, 8 and 11**, with their cases, places and fixes. The other findings belong to M1-59 and M1-61.
- `docs/contracts/m1-policy-rev4.md` §1 (rule ranks, step 3), §2 (D-218, D-223/D-225), §7 (rule validation), §9; `docs/agents/decisions.md` D-218 to D-225.

## Goal
1. **MCP (finding 4):** `evaluate_mcp` checks path-like values as writes. Use `AccessMode::ReadWrite`, and `Role::Write` in `dev`; Fetch keeps Read. A path with spaces is still a candidate path, within the existing caps, as `evaluate_unknown` already does. Every case in the finding is HardDeny under FullAccess and `Allow Any`.
2. **A directory change hides a lower Deny (finding 5):** a call that changes directory (D-218, including D-219's text scan) is covered by no Allow rule in `evaluate_rules`. Lower-ranked Deny rules therefore still apply, as M1-57 rounds 5–6 did for Unread.
3. **Wrapper prefix rules (finding 7):** `validate_allow_command_prefix` removes the modeled wrapper words and their options (`env` and its `NAME=VALUE`, `timeout` and its duration, `nice -n N`, `command`, `exec`, `time`; up to `MAX_WRAP`). It rejects a rule with no wrapped command or with an option it doesn't model, and validates the wrapped command as a rule of its own. Do the same in `app/src/chat/rule-form.ts`, so the form and the daemon agree.
4. **`file:` URLs (finding 8):**
   - trim whitespace;
   - match `file:` in any case, in the `file://[localhost]/…` and `file:/…` forms;
   - drop `?…` and `#…`;
   - percent-decode, with a malformed escape or `%00` giving Unread;
   - check both the raw and the decoded path.
5. **Text (finding 11):** update `app/src/ui/Security.tsx` and rev 4 §9's sentence on commands built at run time to D-223/D-225. They are checked best-effort for always-blocked rules and otherwise always ask, even under FullAccess or Any rules.

## Owned paths
- `crates/atrium-core/src/policy/v4/evaluate.rs`, except `resolve_kv_hard_deny_aliases` and the helpers only it calls (those are M1-59's).
- `crates/atrium-core/src/policy/v4/rules.rs` and `rules/**`.
- `app/src/chat/rule-form.ts` and its tests, `app/src/ui/Security.tsx` and its tests.
- Rev 4 §9's sentence, and only that part of the contract.
- The new test file `crates/atrium-core/tests/m1_gate_r2_rules.rs`, and the handoff `docs/agents/handoffs/M1-60-gate-r2-policy-rules.md`.
- **Not yours:** `tools.rs`, `paths/**`, `dev/**`, the daemon, the adapters. If a fix needs one of them, stop and say so in the handoff.

## Rules
- `docs/agents/README.md`. Never write test data or scripts through a shell heredoc, `python3 -c` or `sh -c`: use the file tools.
- **Tests first.** Every concrete case becomes a row that fails on the branch point, then passes.
- Never loosen a budget or limit. Change an existing expectation only where a finding requires it, and cite it.
- **No HardDeny may be lost.** Ordinary rules must stay valid: `prefix cargo test`, `prefix git status`, `exact python3 scripts/x.py`. List in the handoff any rule that used to validate and is now rejected.
- **Toolchain 1.99.1.** Use `CARGO_TARGET_DIR=/home/rodrigo/.t60 CARGO_BUILD_JOBS=8`. Also run the budget tests (`r4_f1_f2`, `r9_f4`, `r10_f3`, `r11_f5`) with `CARGO_TARGET_DIR=/home/rodrigo/atrium/target` after `cargo clean -p atrium-core`.
- You may run `cargo fmt --all`, `cargo check/clippy/test -p atrium-core`, and `pnpm typecheck` and `pnpm test` in `app/`.
- Commit on your branch (`M1-60: …`). Never push or merge. Finish with the handoff and a short report.
