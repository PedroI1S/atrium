<!-- Reviewer: GPT-6.1 Sol via Codex, read-only. Round 8 = agent/sonnet/M1-64-gate-r3-daemon-adapters 4eb9c69. 2026-12-10. -->

# M1-64 review, round 8 (Codex)

## Verdict

**approve**

Both round 7 findings are fixed, and all 41 protected-service tests pass. I found no remaining issue under D-237’s gated-call threat model and the settled decisions.

## Findings

None.

## Earlier findings

- Round 1 finding 1: Fixed; startup writability filtering removed.
- Round 1 finding 2: Fixed; path-count truncation removed.
- Round 1 finding 3: Fixed; prefix protection avoids gate directory listings.
- Round 1 finding 4: Fixed; apostrophe quoting is P1-compatible.
- Round 1 finding 5: Resolved; manifest feature change removed.
- Round 2 finding 1: Fixed; discovery overflow fails closed.
- Round 2 finding 2: Fixed; missing `..` normalization uses the shared resolver.
- Round 3 finding 1: Fixed; inherited environment cannot select the endpoint.
- Round 3 finding 2: Fixed; dangling-link targets and traversal dependencies are protected.
- Round 4 finding 1: Resolved under D-237/D-238; runtime paths are protected and manager controls Ask.
- Round 4 finding 2: Fixed; blockers and traversal dependencies are protected.
- Round 4 finding 3: Fixed; actual traversal blockers are identified.
- Round 5 finding 1: Fixed; unit-path ancestor links are protected.
- Round 5 finding 2: Fixed; service-manager controls produce Unread (program).
- Round 6 finding 1: Fixed; first missing unit-path components are protected.
- Round 6 finding 2: Fixed; relevant configuration links and targets are protected.
- Round 7 finding 1: Fixed; missing config-target components cannot be created through gated calls.
- Round 7 finding 2: Fixed; entry inspection errors other than NotFound raise the gap.

## Checked and fine

- All **41 protected-service tests passed**, including both round 8 regressions through the real gate.
- The dangling-target regression denies `ln -s /alternate …/new`, `mkdir`, and writes beneath the missing component. The attempted redirection is stopped at its first gated call.
- Enumerable but unsearchable drop-in entries now produce the required non-rememberable Ask.
- The folder check follows links to folders. Skipped files and sockets retain prefix protection, preventing gated replacement with folders.
- Startup races require external mutation during discovery; that falls outside D-237. This daemon establishes protection before serving gated sessions.
- Both new regressions fail against the previous implementation by inspection. Old revisions were not executed.
- No files were edited, created, deleted, or committed.