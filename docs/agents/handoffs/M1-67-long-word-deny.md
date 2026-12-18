# M1-67-long-word-deny handoff

Branch `agent/opus/M1-67-long-word-deny`, issue 29. Done. No contract change.

## The cause
`dev`'s best-effort pass reads every word as a path before it looks at any command, on the call's one budget. A short-option word may hold a value after each of its first 64 letters, so one 4 KB word is 64 paths of up to 4 KB, each copied several times. The memory budget ran out there, and the commands were never matched. The speculative pass in `resolve_kv_hard_deny_aliases` isn't the cause: it has had its own cap since M1-59.

It was wider than the issue says. Every kind of hard deny was lost, with the long word before or after the blocked command, and about 20 long plain paths did the same before that pass even started.

## The fix
- **A reserve for hard denies** (`limits::HARD_DENY_RESERVE_UNITS`, `HARD_DENY_RESERVE_ALLOC_BYTES`; `ComputeBudget::take_hard_deny_reserve`), used once, only by a call that spent its budget. It is added to the budget instead of taken from it, so a call that fits today gets the same verdict.
- **`dev::check_on_reserve`** matches, cheapest first:
  1. the commands of P1's units, which are lexed already;
  2. the commands of the text as `dev` lexes it, with its directories;
  3. the raw text, whatever `dev` made of the line;
  4. the words as paths, without the values inside a short-option cluster.
- It runs wherever a command's budget can run out: before the line is read, inside P1, P2 or the best-effort pass, and for an unknown tool's strings, inside their lexer too.
- The directory a call names (`cwd`) is resolved on the reserve when the budget ran out before that, with the same code as always.
- If the budget ran out before P2's facts were complete, the pass takes none of them: half of them can lend one command's path to another.
- It only adds hits, and only those found before the reserve runs out. The call is already Exhausted, so without a hit it asks, as before.

## The size of the reserve
Measured in a release build on 13 kinds of line, as long as a line can be, at 0, 3 and 6 levels of `bash -c`. Per byte of `MAX_BYTES`:

| Worst line (6 levels, one `é`) | Commands and raw text | With its words as paths | Whole call |
| --- | --- | --- | --- |
| 4 KB words | 691 units, 256 bytes | 1,177 and 673 | 84 ms |
| 490 small commands | 708 and 276 | 1,230 and 708 | 105 ms |

The reserve is 1,344 units and 768 bytes. The bytes are the sum of everything allocated, not what is held at once.

## Tests
- `crates/atrium-core/tests/m1_67_long_words.rs`, through the real gate, in Home and in Full Access:
  - the issue's three lines;
  - 15 blocked commands, before and after one and twenty long words;
  - long plain paths, full lines, and 1,000 operands;
  - long words in nested scripts, `eval`, a loop, a substitution, a here-doc and a pipe;
  - full lines at 1, 3 and 6 levels of nesting, with and without a character wider than a byte;
  - the raw text beside too many units, too many words, and words too costly for the reserve;
  - lines with nothing to block, which still ask.
- In `evaluate/tests.rs`:
  - `hard_denies_are_matched_on_the_reserve_wherever_the_budget_ends`: 16 calls on real files, each with its budget cut at 600 places (300 in compute, 300 in storage). The hard deny is there at every place, or at none;
  - `an_unknown_tools_long_words_keep_its_hard_denies`.

Round 1's gate tests were run on `dev`: five of the six fail there, and the sixth, `an_exhausted_line_with_nothing_to_block_asks`, guards against false blocks. The tests added in rework round 1 were run on round 1's code (below), not on `dev`.

**One older test changed:** `r10_f3_repeated_redirects_globs_and_merged_cwds_stay_linear` (`m1_gate_bypasses.rs`) pinned this very gap. Its line of 241 commands ended in `sudo id` and was expected to ask, because the budget ran out first. It is now a hard deny.

Full run on macOS after rework round 1: format and clippy clean, 1,734 tests passed, none failed. Round 1's commit passed CI on Linux and macOS.

## Rework round 1 (`docs/agents/reviews/M1-67-long-word-deny-round1.md`)
All 7 findings are correct and fixed. The new tests for 1 to 6 fail on round 1's code.

1. **False blocks from half-built facts:** dropped when the budget ran out before they were complete. `cat f; cd sub && rm -rf f`, where only the first `f` leaves the project, was blocked at 8 of 200 places.
2. **Nothing matched when the budget ended inside P1:** the pass now always gets the line itself.
3. **Unknown tools:** the reserve is used wherever the budget ran out.
4. **The call's `cwd`:** resolved on the reserve by the usual code (`start_on_reserve`), so `~`, `$HOME`, `$PWD` and links read the same.
5. **The raw text:** kept when `dev` gives up on a line, and read before the words.
6. **The reserve's size:** measured again as above, and raised from 640 and 224.
7. **Uncharged storage:** `target_paths_of` reads the directories in place, resolves an absolute target once and charges each result; `reserve_hits` charges its lists. The one change for a call within its budget: a target with no path of its own costs 24 bytes more.

The two bugs the review found on `dev` are in issue [PedroI1S/atrium#48](https://github.com/PedroI1S/atrium/issues/48) (D-P012).

## What stays an Ask
Only on a call that spent its budget:
- **A value inside a short-option cluster** that is found nowhere else on the line: a path (`tar -cf<path>`) or a `sed` or `awk` script. Reading those values is what spends the budget. P2 and the speculative pass read them first, as before.
- **A path that is only wrong through a link** (`rm -rf link`), when P2 didn't finish. `dev`'s own pass doesn't follow every link.
- **Calls that aren't command lines:** file tools, fetches and MCP calls don't use the reserve. Issue 29 is about command lines.
