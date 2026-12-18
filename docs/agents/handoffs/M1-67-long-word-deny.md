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
  3. the words as paths, without the values inside a short-option cluster, and the raw text.
- It runs in the three places where a command's budget can run out: after the best-effort pass, when P1 itself can't finish, and for an unknown tool's strings.
- It only adds hits, and only those found before the reserve runs out. The call is already Exhausted, so without a hit it asks, as before.

## The size of the reserve
Measured on the worst line found: 122 KB of 4 KB words inside six nested `bash -c`. Its commands take 545 units and 189 bytes per byte of `MAX_BYTES`; the reserve is 640 and 224. That call takes about 35 ms in a release build.

## Tests
- `crates/atrium-core/tests/m1_67_long_words.rs`, through the real gate, in Home and in Full Access:
  - the issue's three lines;
  - 15 blocked commands, before and after one and twenty long words;
  - long plain paths, full lines, and 1,000 operands;
  - long words in nested scripts, `eval`, a loop, a substitution, a here-doc and a pipe;
  - full lines at 1, 3 and 6 levels of nesting;
  - lines with nothing to block, which still ask.
- `hard_denies_are_matched_on_the_reserve` in `evaluate/tests.rs`: a budget spent before the line is read, a call with its own directory, and an unknown tool.

Five of the six tests in the new file fail on `dev`. The sixth, the lines with nothing to block, passes there too: it guards against false blocks.

**One older test changed:** `r10_f3_repeated_redirects_globs_and_merged_cwds_stay_linear` (`m1_gate_bypasses.rs`) pinned this very gap. Its line of 241 commands ended in `sudo id` and was expected to ask, because the budget ran out first. It is now a hard deny.

Full run on macOS: format and clippy clean, 1,731 passed and that one test failed. After its update, its file passes (124).

## What stays an Ask
On an exhausted call, a path that is only found inside a short-option cluster (`tar -cf<path>` with the rest of the line too costly) may still ask instead of being blocked. Reading those values is what spends the budget. P2 and the speculative pass read them first, as before.
