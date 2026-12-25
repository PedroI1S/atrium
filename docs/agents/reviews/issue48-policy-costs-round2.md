# issue48-policy-costs review, round 2 (Sonnet)

Reviewed by a Claude Sonnet subagent, the exception to the pairing rule that D-P016 allows while `agy` has no quota.

## Verdict

**request changes**

## Findings

1. **High: a `sudo` behind nested `-S` asks on `dev`, and by my reading of the code is allowed under Full Access here.**
   - **Where:**
     - `crates/atrium-core/src/policy/v4/evaluate/dev/shell.rs:4733` and `:4838` (`settled!`).
     - The same file at `:4436` (only 16 `-S` values are spliced).
     - `crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:889-941` (`unknown_words_could_be_dangerous` splits on whitespace and keeps the quotes).
   - **Line:** call it L. It is `env `, then `-S` 40 times as one word (`-S-S…-S`), then ` -S '-S "sudo id"'`. As I read `env -S`, it really runs `sudo id`.
   - **Why it is allowed here:**
     - **Primary reading:** it splices 16 times and then skips the words, so it never reaches `sudo`. The only trace of the last value is the payload `-S "sudo id"`, which is lexed as a command called `-S`.
     - **Expansion:** it goes depth-first through the first word's suffixes. Both lists reach 32 long before the last value is split again, so `sudo id` is one of the readings left out.
     - **Word check:** the tokens of the last value are `-S`, `"sudo` and `id"`. `"sudo` is not in `PRIV` or any other list, and nothing else in these words counts as dangerous, so no `Exhausted` part is recorded.
     - **Other passes:** the rev4 lexer's env scan (`lex/best_effort.rs`, `extract_env_payloads`) stops at the first attached `-S`. I found no raw-text check for privilege escalation.
   - **Verdicts:**
     - On `dev`, with 15 or fewer `-S` the primary reading reaches `sudo` and the line is denied.
     - At 40, `dev`'s recursion runs out, so it asks (the handoff's own result for `-S` 40 times).
     - Here, at 32 to 40, the expansion ends early and fits the budget, so the verdict is `Allow` under Full Access.
     - Lengths of about 16 to 19 may also finish here because the expansion is now cheaper. I did not measure that.
   - **Same hiding:** `git push -f` in place of `sudo id` hides the same way (`"git`).
   - **Confidence:** this comes from reading the code; I ran nothing. Confirm it with a gate test before fixing.
   - **What it contradicts:** brief point 5 (an Ask must not become an Allow) and the handoff's "None became weaker" (lines 62-64). Its `sudo id` probes put the command in positions the primary reading or the word check can see.
   - **Fix:**
     - In `unknown_words_could_be_dangerous`, also check each whitespace token with `'`, `"` and `\` removed, keeping the current check. It is stricter than `dev`, and only for lines where a reading was already left out.
     - Add a five-preset test for L at 16, 32 and 40, with both the `sudo id` and `git push -f` tails.
     - Removing `settled!` alone would probably restore the Ask at 32 to 40, but would not cover any shorter length that now finishes.
     - Correct the handoff's claim.

## Already on dev

- **The blind spot itself.** `dev` also drops readings past the 32nd (`MAX_UNKNOWN_EMIT`), and its word check does not see through quotes. For L, `dev` denies or runs out before that matters. This change makes it reachable by ending, or cheapening, the expansion.
- **Repeated quoted `-S` readings stay quadratic** (issue #98).

## Checked and fine

- **Round 1, finding 1: the writer is right.** `push_bounded_vec` has `val.is_empty() ||` both on `origin/dev` and at the base commit `93ac832a`.
- **Round 1, finding 2: fixed.** Quoting starts at the first word a payload can take. The split-value tail indices never decrease, so no later payload loses its tail. I found no new fault.
- **Round 1, finding 3: fixed.** The covering raw line now makes the test fail if covered units take a slot.
- **Expansion equivalence.** Apart from the budget effect in finding 1:
  - The order of the lists, the depth and word limits, `script`/`flock`, command substitution and empty values match `dev`.
  - `settled!` only skips work that could add nothing to either list.
- **Raw-text functions.** `raw_ssh_names` and `ssh_private_at` (including the cached ends) and `raw_pipe_to_shell` with `Run::settles` give `dev`'s answers. `shell::unwraps` and `STDIN_SCRIPTS` cover every arm that matters.
- **Cost.** The four spots in the issue are met. I found nothing large that is uncharged and no line that gets much dearer, apart from point 2's disclosed list charge.
- **Tests.** The new tests count charges rather than time, depend on no place, and check what they say.
