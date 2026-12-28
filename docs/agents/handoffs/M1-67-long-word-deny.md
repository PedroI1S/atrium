# M1-67-long-word-deny handoff

Branch `agent/opus/M1-67-long-word-deny`, issue 29. Done. No contract change.

## The cause
`dev`'s best-effort pass reads every word as a path before it looks at any command, on the call's one budget. A short-option word may hold a value after each of its first 64 letters, so one 4 KB word is 64 paths of up to 4 KB, each copied several times. The memory budget ran out there, and the commands were never matched. The speculative pass in `resolve_kv_hard_deny_aliases` isn't the cause: it has had its own cap since M1-59.

It was wider than the issue says. Every kind of hard deny was lost, with the long word before or after the blocked command, and about 20 long plain paths did the same before that pass even started.

## The fix
- **A reserve for hard denies** (`limits::HARD_DENY_RESERVE`; `ComputeBudget::take_hard_deny_reserve`), used once, only by a call that spent its budget. It is added to the budget instead of taken from it, so a call that fits today gets the same verdict.
- **`dev::check_on_reserve`** matches in six steps:
  1. the commands of P1's units, which are lexed already, following no `cd`;
  2. the commands of the text as `dev` lexes it, following no `cd`;
  3. those commands again, each where the line's `cd`s leave it;
  4. the raw text, whatever `dev` made of the line;
  5. the words as paths, without the values inside a short-option cluster, when they name the same path from any folder;
  6. those words again, each where the line's `cd`s leave its command.
- **Each step has its own share** of the reserve, plus what the steps before it left. No step can spend a later one's. Steps 3 and 6 are the only ones whose cost depends on the line's folders.
- It runs wherever a command's budget can run out: before the line is read, inside P1, P2 or the best-effort pass, and for an unknown tool's strings, inside their lexer too.
- The directory a call names (`cwd`) is resolved on the reserve when the budget ran out before that, with the same code as always.
- If the budget ran out before P2's facts were complete, the pass takes none of them: half of them can lend one command's path to another.
- It only adds hits, and only those found before the reserve runs out. The call is already Exhausted, so without a hit it asks, as before.

## The size of the reserve
Measured in a release build on lines up to the longest a line can be (128 KB). Each figure is compute units and allocated bytes, per byte of `MAX_BYTES`:

| Step | 490 small commands, 6 levels of `bash -c`, one `é` | 64 long folders, 440 commands | Its share |
| --- | --- | --- | --- |
| 1. P1's commands | 138, 16 | 26, 6 | 192, 32 |
| 2. the text's commands | 495, 253 | 41, 16 | 640, 352 |
| 3. in their folders | 134, 1 | 228, 99 | 256, 160 |
| 4. raw text | 73, 6 | 63, 5 | 96, 16 |
| 5. words | 284, 59 | 56, 15 | 352, 80 |
| 6. words in their folders | 520, 431 | 632, 316 | 512, 384, and what the others left |
| Whole call | 104 ms | 56 ms | |

The slowest of the 19 kinds of line measured takes 118 ms. The bytes are the sum of everything allocated, not what is held at once.

## Tests
- `crates/atrium-core/tests/m1_67_long_words.rs`, through the real gate, in Home and in Full Access:
  - the issue's three lines;
  - 15 blocked commands, before and after one and twenty long words;
  - long plain paths, full lines, and 1,000 operands;
  - long words in nested scripts, `eval`, a loop, a substitution, a here-doc and a pipe;
  - full lines at 1, 3 and 6 levels of nesting, with and without a character wider than a byte;
  - the raw text beside too many units, too many words, and words too costly for the reserve;
  - 64 long folders, folders inside folders, and commands with 3,000 operands;
  - lines with nothing to block, which still ask.
- In `evaluate/tests.rs`:
  - `hard_denies_are_matched_on_the_reserve_wherever_the_budget_ends`: 17 calls on real files, each with its budget cut at 602 places (301 in compute, 301 in storage). The hard deny is there at every place, or at none;
  - `an_unknown_tools_long_words_keep_its_hard_denies`.
- In `dev/tests.rs`: `m1_67_r2_each_step_of_the_reserve_keeps_its_share`, with no units from P1, and `m1_67_r3_a_step_cut_short_lends_nothing_to_the_next`: lines with nothing to block, with the steps' budget cut at 402 places (201 in compute, 201 in storage) for each step it can end in.

Round 1's gate tests were run on `dev`: five of the six fail there, and the sixth, `an_exhausted_line_with_nothing_to_block_asks`, guards against false blocks. The tests added in rework round 1 were run on round 1's code (below), not on `dev`.

**One older test changed:** `r10_f3_repeated_redirects_globs_and_merged_cwds_stay_linear` (`m1_gate_bypasses.rs`) pinned this very gap. Its line of 241 commands ended in `sudo id` and was expected to ask, because the budget ran out first. It is now a hard deny.

Full run on macOS after rework round 3: format and clippy clean, 1,738 tests passed, none failed. The commits of round 1 and of its rework passed CI on macOS; see the pull request for Linux.

## Rework round 1 (`docs/agents/reviews/M1-67-long-word-deny-round1.md`)
All 7 findings are correct and fixed. The new tests for 1 to 6 fail on round 1's code.

1. **False blocks from half-built facts:** dropped when the budget ran out before they were complete. `cat f; cd sub && rm -rf f`, where only the first `f` leaves the project, was blocked at 8 of 200 places.
2. **Nothing matched when the budget ended inside P1:** the pass now always gets the line itself.
3. **Unknown tools:** the reserve is used wherever the budget ran out.
4. **The call's `cwd`:** resolved on the reserve by the usual code (`start_on_reserve`), so `~`, `$HOME`, `$PWD` and links read the same.
5. **The raw text:** kept when `dev` gives up on a line, and read before the words.
6. **The reserve's size:** measured again as above, and raised from 640 and 224.
7. **Uncharged storage:** `target_paths_of` reads the directories in place, resolves an absolute target once and charges each result; `check_on_reserve` charges its lists. The one change for a call within its budget: a target with no path of its own costs 24 bytes more.

The two bugs the review found on `dev` are in issue [PedroI1S/atrium#48](https://github.com/PedroI1S/atrium/issues/48) (D-P012).

## Rework round 2 (`docs/agents/reviews/M1-67-long-word-deny-round2.md`)
The one finding is correct and fixed. `words::walk` copied and hashed every folder the shell may be in at every command, so 64 long `cd`s spent the reserve before any command was matched.

1. **Shared lists:** commands that run in the same folders share one list (`DirList`), and a list that didn't change isn't hashed again. `real_cwds` also reads each list once.
2. **One walk:** the words are read on the folders the first walk found (`words::walk_words`).
3. **Shares:** the six steps above replace one reserve spent in order, so an expensive step no longer costs the others theirs.
4. **Found while measuring:** for each operand of a writer (`rm`, `tee`, `shred`), the device check read all of the command's operands again, so 3,000 short names spent the reserve too. Each command now has an index of its words (`Ctx::positions`).

Points 1 and 4 also change calls within their budget, in cost only. To check it, the old and the new walk were run side by side on 60,000 generated lines, each read two ways (120,000 walks): the folders, words and paths were the same in all of them. The new walk cost no more in 97% of them, and at most 1.24 times as much in the rest. That comparison isn't in the repository, as it needs the old code.

The new tests for 64 folders and for 3,000 operands fail on round 1's rework.

The review's two new bugs on `dev` (quadratic reading of the raw text) were added to issue 48.

## Rework round 3 (`docs/agents/reviews/M1-67-long-word-deny-round3.md`)
Both findings are correct and fixed.

1. **False blocks from a line read in part:** when a step's share ran out inside the lexer, the next step, with its own share, trusted the commands read so far. A `cd` in a here-doc that wasn't placed yet was missing, so `rm -rf ../ok` after `cd sub` looked outside the project. `check_on_reserve` now keeps nothing a step read only in part: a text lexed in part, folders found in part, or the protected paths. The new test finds 55 false blocks without the fix and none with it.
2. **`word_hooks`' index:** each text's list of places is shared and looked up once, after its cost is charged.

## What stays an Ask
Only on a call that spent its budget:
- **A value inside a short-option cluster** that is found nowhere else on the line: a path (`tar -cf<path>`) or a `sed` or `awk` script. Reading those values is what spends the budget. P2 and the speculative pass read them first, as before.
- **A path that is only wrong through a link** (`rm -rf link`), when P2 didn't finish. `dev`'s own pass doesn't follow every link.
- **Calls that aren't command lines:** file tools, fetches and MCP calls don't use the reserve. Issue 29 is about command lines.
- **A hit that depends on an earlier `cd`** (`rm -rf ../other`, `cat id_rsa`), when the line's folders times its commands or words are more than steps 3 and 6 can read: 31 folders with 3.7 KB names followed by 440 `cd a&&`, or by an `rm` of 1,500 names. No fixed budget covers every such line. What doesn't depend on the folder is still blocked there.
