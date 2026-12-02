# M1-51-gate-review: the M1 gate review (security and architecture)

Reviewers (PLAN §8, §8.5): **GPT-6 Astra** (architecture, scope and the overall verdict) and **Gemini 4 Argon** (security), each read-only, independently, on the same snapshot. The driver confirms both at dispatch, or names a stand-in if a provider's usage is out (see "Reviewers and availability").
Go to write this brief: D-197 (Pedro, 2026-12-02). **Dispatch needs its own go.**
Snapshot: the `dev` commit the orchestrator names at dispatch. Its code must be identical to `d3864400`'s (verified green on macOS, `reviews/dev-verify-macos-2026-12-02.md`, and on Linux at `0492247`, D-193); only docs may differ.
Worktree: `../atrium-wt/M1-51-gate-review`, detached at the snapshot. Reviewers write nothing there; the orchestrator saves each final message as the review file.

## Goal
Decide whether M1 ("Daemon + Home + attention", PLAN §5) is delivered well enough for Pedro to sign it off, which merges `dev` into `main` (PLAN §8.9). Each reviewer gives a verdict, **pass**, **pass with conditions** or **fail**, and every finding with a concrete case, `file:line` and a fix. Under D-120, every finding becomes rework before the sign-off unless the driver records an exception.

## What the gate covers
- **PLAN §5 M1**, every bullet: the workspace, protocol and TS generation, the SQLite store, `atriumd` and its lifecycle (detached start, single instance, crash reaping, the launchd/systemd option), `atrium-client`, the Tauri shell, the tray; Home chat with Claude Code and Codex, the read-only and approval policy, resume; the thread state machine, inbox v1, the approval queue, question forms, native notifications, `⌘J`; approval rules and the hard-deny list; native session ids, Markdown/JSONL export, daily DB snapshots.
- **`docs/contracts/m1.md`** (rev 3 with 3.1), §1–§15, and **`docs/contracts/m1-policy-rev4.md`**, which replaces `m1.md` §9 (CR-20, D-157), with its §3 amendment and §11 items 16–17 (D-176).
- **The M0 gate's conditions** (`reviews/M0-gate.md`, G1–G6 in `m1-must-fix.md`) that apply to M1.

## Read first
1. `PLAN.md` §3 (the parts M1 implements), §5 M1, §8.
2. Both contracts above, in full.
3. `docs/agents/m1-must-fix.md`, in full: what is fixed, what was moved to M2 or later (the `agy` items A1–A11, N5, L10) and why.
4. `docs/agents/reviews/M1-20-gate-audit.md`: the promise-by-promise audit of `dev` at `b8ebe26` (2026-11-16). **It is stale:** policy rev 4 (P0–P5, M1-36 to M1-41), the integrated rev 4 review (`reviews/rev4-integrated-review-round1.md` to `-round4.md`), M1-42 to M1-50 and the live Codex checks all came after it. Use it as a map, not as evidence.
5. `docs/agents/decisions.md` from D-104 on, and `docs/agents/change-requests.md` (CR-16 to CR-22; CR-21 and CR-22 are M2, not M1).
6. The evidence already gathered (cite it; don't redo it):
   - verification: `reviews/dev-verify-macos-2026-12-02.md` (macOS: workspace 1193/0/1, vitest 383, build, M1 demo 27/27) and D-193 (Linux, same code);
   - the M1 demo: `app/scripts/m1_demo.py` (27/27 on macOS and on Linux, the Linux run on a real home, D-188) and `reviews/M1-21-demo.md`;
   - performance (§14): `docs/spikes/M1-macos-checks.md` (last section, D-196) and the Linux numbers in `status.md` and D-111;
   - the live Codex checks X1–X3: `reviews/M1-08L-live-codex.md` with its addendum, D-189, D-190, D-193;
   - the policy reviews: the integrated rev 4 review rounds above, and P5's reviews `reviews/M1-41-*`.
7. The code: `crates/*`, `app/src/**`, `app/src-tauri/**`, `scripts/`.

## Astra: architecture, scope and the overall verdict
1. **Promise table.** Refresh M1-20's table at the snapshot: one row per PLAN M1 bullet and per normative "must"/"never" in both contracts, with the code (`file:line`), the test or check script that proves it, and a verdict: delivered; delivered, untested; partial (say what's missing); missing; out of M1 (cite the decision). Mark every row whose verdict changed since M1-20.
2. **Contract conformance.** Crate boundaries and ownership (`m1.md` §2), the protocol and its TS generation (§6), the store (§7), the thread state machine (§8), lifecycle and supervision (§10), client and windows (§11), rendered content (§12), history (§13). Flag any public type or wire change that no contract, CR or decision covers.
3. **Performance (§14).** Check the evidence against each §14 row, on both platforms: TTI, idle memory, streaming (with D-111 and D-196's reading), the daemon numbers. Say which rows have no evidence on one platform.
4. **Process items for the gate:** every `#[ignore]` and skipped vitest, with its reason, and whether any hides an open defect; flaky tests and their owners (N16 to N19, N21); `scripts/doctor`'s preflight (D-030).
5. **Fitness for M2.** D-195 moves the project into Atrium after M2 stage 1. Name anything in M1's architecture that stage 1 (folders, a worktree per thread, the checks runner, diff, terminal, commit and push) would have to undo. These are findings only if they are M1 defects; otherwise list them as notes for M2.

## Argon: security
1. **The enforcement promise (`m1.md` §3, §4, §5; rev 4 §1, §2, §9).** Interception coverage, policy decision and OS isolation are kept apart in the code and in the UI (the enforcement badge, Settings → Security), and no text claims more than the code delivers. Check the coverage each adapter reports against what the live checks proved (D-190: Fetch and Subagent NotIntercepted on Codex; hooks Unknown).
2. **The policy evaluator (rev 4).** Look for any line that reaches **Allow**, or an unrememberable Ask that should be HardDeny, on: credential reads (§5's protected set, links, globs, case and Unicode spellings, hard links), deletes outside the workspace, Atrium's own folders, pipe-to-shell, privilege escalation, force-push to protected branches, disk wipes. Use the rev 4 contract's own text for every expected verdict. The integrated rev 4 review closed at 0 findings; look for what it couldn't see: interactions with `SessionGate`, the rules, the daemon and the adapters, and real homes (D-188's large `~/.gemini`).
3. **Budgets (§8).** Exhaustion never creates a hit and never drops a Deny; no input makes the gate slow enough to stall a turn.
4. **The daemon's trust boundary (`m1.md` §4).** Socket permissions and peer identity, client roles, the `Dev` acceptance of `perf`/debug builds versus a release build, rate limits and lane caps, and what a same-user process can and can't do.
5. **The adapters.** Claude: settings, plugin and hook detection, and the badge when detection is incomplete (M0 gate). Codex: Atrium never launches it with `approvalPolicy: "never"` outside FullAccess, nor with a granular policy (D-190's open X3 item), and `.rules` files are reflected in the reported coverage. Both: an approval decision binds to the exact call it was asked for; nothing redeems a ticket twice; a dead or killed agent's processes are reaped (N3, N7, N8).
6. **Exports and snapshots.** Files are `0600`, never replace an existing file (M1-48), and contain nothing the user didn't see; DB snapshots and their location.
7. **Known limits.** Settings → Security lists the git-config, same-user and no-isolation limits. Say whether any other limit should be listed there.

## Reviewers and availability
- **Astra** runs through Codex (`scripts/agent-run codex gpt-6-astra …`, `codex exec -s read-only`, as for the M0 gate, D-031). Pedro's Codex usage was out on 2026-11-24 (D-162); rodrigo's account has run Codex since. If it is still out on the dispatching driver's account, the driver picks: wait, run it on the other driver's shift, or a stand-in (the orchestrator suggests Claude Opus 5.5 read-only, since much of M1 was written by Gemini and Codex models; Opus and Sonnet wrote a share too, so say which parts each reviewer's own provider wrote).
- **Argon** runs through `agy` (`scripts/agent-run agy …`, read-only policy). Its quota ran out once (D-117). If it's out, the driver picks a stand-in from another provider than Astra's.
- The two reviews run one after the other or in parallel; they don't build or test, so D-123's one-build rule isn't at stake.

## Rules for both reviewers
- **Read-only.** Don't modify any file, don't build, don't run tests, the app, the benches or any provider. The verification is done; cite it. If a finding needs a run to confirm it, describe the exact command and input, and the orchestrator runs it.
- Report only real defects or real gaps against PLAN, a contract or a decision. No style preferences.
- Every finding has: a severity (**blocker**: must be fixed before sign-off; **major**; **minor**; **nit**), a concrete case (input, setting, filesystem setup, expected against actual), `file:line`, and a fix. Group findings by area.
- Don't re-report a recorded, decided limit as new (cite its decision instead), but do say if the decision no longer holds on the snapshot.
- **Escalate at the top of the review**, marked **security**, anything that reaches Allow on a credential, deletes outside a workspace, or lets a same-user process act as the user's Atrium.

## Output (the reviewer's final message; the orchestrator saves it)
- Astra → `docs/agents/reviews/M1-gate-astra.md`; Argon → `docs/agents/reviews/M1-gate-argon.md`.
- `## Verdict`: pass, pass with conditions, or fail, with one paragraph.
- `## Findings`: numbered, with severity, grouped by area.
- Astra only: `## Promise table` (item 1) and `## Notes for M2` (item 5).
- `## Evidence`: what you relied on from earlier reports, and what you checked in the code yourself.

## After the reviews (for the driver)
1. The orchestrator merges both reviews into one list for the driver, with duplicates marked.
2. Every finding becomes rework under D-120, each in a task with the driver's go. The same reviewer re-reviews the fixes.
3. Still owed at sign-off, outside the review: Pedro's manual check of M1-48's save panel on macOS (D-193).
4. Pedro signs off: `dev` is merged into `main` and pushed (PLAN §8.9), and the decision is recorded.
