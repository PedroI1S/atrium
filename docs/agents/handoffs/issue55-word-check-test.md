# issue55-word-check-test handoff

Branch `agent/opus/issue55-word-check-test`, issue 55. Two tests in the file no longer depend on their folder. No policy change, no contract change. Everything is verified except round 3's new "stair" check (below).

## The cause
Each call has 8,388,608 bytes of memory budget, and an eighth of it is set aside for Deny rules. Before a line is read, the gate lists every folder above home (D-145), so a longer path and more entries beside it leave less for the line. The test compared a line with and without a search, and asked for the same hard deny in both. The one with the search needs a little more, so a line whose budget ended between the two failed.

Measured on today's `dev`, on the least budget at which a later hard deny is still found (steps of 32 KiB):

| Change | Moves the edge by |
|---|---|
| One more 4,000-character path on the line | about 357 KiB |
| The root 100 characters longer | 128 KiB |
| 200 folders beside the root | 32 KiB |

The lengths 14 to 28 are about 357 KiB apart, so moving the edge by 32 or 128 KiB decides whether one of them ends inside the gap. That is why it came and went. I didn't run the old commits.

**It no longer fails on today's `dev`.** The failing runs were on `7e95022c` and `ba4c285e`, without M1-67's reserve for hard denies (merged later the same night). The reserve finds the later `cat` whatever was spent before it. So the old test passed, but its loop no longer showed anything about the share.

## What changed (`crates/atrium-core/tests/m1_gate_r3_tools.rs`)
1. **The root is chosen by the test** (`World::rooted`): by default a root of 40 characters with nothing beside it, and one of 140 with 200 folders beside it, on two threads. `ATRIUM_TEST_ROOT=<length>:<siblings>` runs one other root. The siblings are removed with it.
2. **The share is checked at the edge, without the reserve** (`verdict_on`, `least_alloc`). For each length the test measures the least budget at which the line with a cheap search (`-g nofile`) still finds the later hard deny. The real search must find it with 64 KiB and with 256 KiB more. The edge is measured on the same root, so it moves with it.
3. **The one budget for all of a call's search words is checked the same way** ("stair"). The same 150 `-e` words, two long paths and `sub/klink` are read in both orders. `least` is the least budget that finds the link before the words. The line with the words first must find it on `(least + 64 KiB) × 8/7`, which leaves room for the eighth the words may take.
4. **`big/` gets as many files as the root needs.** A match costs its whole path, so the fixed 86 matches were also tied to the folder. The test adds files until the check runs out, then asks for the hit.
5. **`m2s1_06_the_word_check_never_grows_the_calls_list`** had the same weakness and got the same fix: the same two roots, and both lines must be a hard deny at each of its 40 lengths. At four of them it also checks the edge without the reserve; all 40 would take too long.

## Why it is as strict as before
- Every line, all lengths 14 to 28 and every preset are still there, on the real gate with its real budget. No length is skipped any more, and no Ask is accepted. The checks at the edge come on top.
- The hit found before the check ran out is also checked on the least budget that finds it, where the check must have run out.
- One thing is different: `big/` has 81 matches or fewer, depending on the root, instead of 86. It is always enough for the check to run out, which is what the 86 were for.

## Can a real call lose a hard deny there? (Pedro's decision, D-013)
Yes, in two ways, both already on `dev`. The call then becomes a non-rememberable Ask (Exhausted). It was never an Allow where a hard deny was owed. The numbers are the orchestrator's measurements on the real gate (macOS, `real_calls.rs`, not in the repository).

**1. A later command whose file only the main pass (P2) recognises.** When the budget ends before P2 reaches that command, only the reserve is left. It reads names, and follows links only on a line that changes no folder (`at_start` in `evaluate/dev/deny.rs`). It never compares file identities.

| Line | Lost from, root 40 and 0 siblings | Lost from, root 140 and 200 siblings |
|---|---|---|
| `cat <long paths>; echo x; cat hl/key`, a hard link to a key | 22 long paths and one of 2,050 characters | 22 and one of 550 |
| `cd sub && cat <long paths> && cat klink`, a link to a key | 22 and one of 1,950 | 22 and one of 550 |
| `cat <long paths>; echo x; cat ~/.ssh/id_rsa` | never, up to 28 | never, up to 28 |

A long path has 4,000 characters. **The same line can be blocked in one home and ask in the other:** the first with 22 long paths and one of 1,300, the second with 22 and one of 1,250. That was measured in Home and in Full Access; by the code it holds in every preset. At the length the review gave (21 and one of 2,400) both roots still block, so the example built from the scale was wrong.

**2. A hit that only D-P011's check finds.** `search_word_hits` expands a glob in full before it records any match. When the expansion alone spends the check's share, the hit is lost, and nothing else looks for it.
- **Line:** `rg -g big/* '^' empty`, with a link to a key in `big/` and 100-character names. No earlier words are needed.
- **Lost from:** 128 files on the root of 40, and 91 on the root of 140 with 200 siblings, in Home, Careful, Normal and Trusted.
- **Full Access** doesn't count such a hit: it allows the line while the check finishes, and asks once it runs out (between 70 and 80 files, and between 40 and 50).
- D-P011 already accepts that the check runs out past about 75 matches and asks. New here: the number falls as home's path grows, and past a point the hit itself is lost.

## Verified (orchestrator, macOS)
- On `444f8f64`: format and clippy are clean, and `atrium-core` has 993 tests passed, none failed. The whole test file took 19.8 s.
- In round 1 the share test passed on roots of 40, 95, 140 and 220 characters, with and without 200 siblings.
- **It catches the bug.** Without the two `/ 8` caps in `check_search_word`, both tests fail.
- **Round 2's stair check caught nothing:** it still passed without the shared budget. Round 3 replaces it.

## Round 3: the stair check, to verify
I haven't run it. `cargo fmt --all` and `cargo check -p atrium-core --tests` are clean.

What I expect. The first and last columns are the orchestrator's measurements of the same line, in steps of 256 KiB; the middle one is worked out from the first:

| Root | Least budget, as it is | What the test gives | Least budget without the shared budget |
|---|---|---|---|
| 40, 0 siblings | 2 to 2.25 MiB | 2.1 to 2.7 MiB | 3.5 to 3.75 MiB |
| 140, 200 siblings | 2.25 to 2.5 MiB | 2.3 to 3 MiB | 4.75 to 5 MiB |

The first two ranges overlap, but the test can't give less than the line needs: it adds the whole eighth the words may take, and 64 KiB. It prints what it gave ("stair on … bytes"). The check adds about 12 verdicts for each root.

1. **It passes** (in fish, from the worktree):

   ```
   env CARGO_TARGET_DIR=/Users/pedro/.t-55 cargo test -p atrium-core --test m1_gate_r3_tools -- --nocapture
   env CARGO_TARGET_DIR=/Users/pedro/.t-55 cargo clippy -p atrium-core --tests -- -D warnings
   ```

2. **It catches the missing rule.** In `check_search_word` (`crates/atrium-core/src/policy/v4/paths/command.rs`), in a scratch copy, make the two caps `ctx.budget.remaining_units() / 8` and `ctx.budget.remaining_alloc_bytes() / 8`, without `ctx.search_left`. Then `m2s1_06_the_word_check_keeps_its_hits_and_its_share` must fail with six lines that start with `stair [`, three for each root, each an Ask (Exhausted).

## Not covered
- macOS only; nothing was run on Linux.
- More than 4,096 entries in one folder above home is a different limit (a listing cap, not the budget), and I didn't try it.
- `m2s1_06_the_word_check_stays_linear` and `m2s1_06_a_big_cwd_does_not_pad_the_search` also depend on a budget or a cap. I left them alone and didn't measure their margin.

## A rule I broke
In round 1 I wrote temporary test code for two measurements through a shell heredoc, and it held command lines that name credential files, which rule 6 forbids. Nothing in them ran as a command, and no credential path was read. That code is not in the branch, and its numbers are not used here.
