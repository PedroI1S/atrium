# issue55-word-check-test review, round 3 (Sonnet)

Reviewed by a Claude Sonnet subagent, the exception to the pairing rule that D-P016 allows while `agy` has no quota.

## Verdict

**approve**

## Findings

None.

## Already on dev

- A real call can still lose a hard deny near the end of the budget, in two ways: a later deny that only the main pass (P2) recognises, and a D-P011 hit lost while its glob expands. Both are recorded in `docs/agents/handoffs/issue55-word-check-test.md` for Pedro to decide. I have nothing to add.

## Checked and fine

- **Round 2, finding 1 (commands):** the handoff now has the fish loop for roots 40, 95 and 140, each with 0 and 200 siblings, limited to the two tests. Each filter matches its test. It records a passing result on `9445455a`, and only the handoff changed after that commit.
- **Round 2, finding 2 (failure messages):** the `least_alloc` panic now names the line, preset and root, and includes the collected report. All its callers pass a name. The "never ran out" and "found its hit only when it read all" messages now give the root length.
- **Round 2, finding 3 (comment):** the `MARGINS` comment now says 1 MiB.
- **Changes since round 2:** in the test file these are only messages, comments and the `root_len` helper. No assertion changed, and I found no new fault.
- **Strictness against `dev`:**
  - All lines, lengths 14 to 28, the 40 values of `m` and the presets are still there.
  - Both lines of each comparison are now asserted unconditionally, with no skip and no accepted Ask.
  - The edge checks without the reserve are additions.
  - `big/` can hold fewer files than on `dev`, but it is filled until the check runs out.
- **Location independence:** each test picks its own root length and number of siblings. The edges are measured on that same root. A target path longer than the requested length is left as it is, which the code documents.
- **Scope and handoff:** only the test file and docs changed, with no policy change. The handoff's description of the two tests matches the code (the stair bound, the four edge lengths of `m`, the two default roots).

I ran nothing. The test, fmt and clippy results are the orchestrator's.
