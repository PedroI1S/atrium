# M1-41-rev4-p5-integration (P5): review round 4

Reviewer: Codex GPT-6.1 Sol `high`, read-only (rodrigo's machine). Writer: Opus 5.5. **D-155 count (D-175): 12 → 17 → 10 → 9.**

## Verdict

**Request changes — 9 new findings.** Reviewed `dev...HEAD` at `29fc5b3`, using the current documents on `dev`. No files were modified and no tests were run locally.

The orchestrator’s Linux verification reports **1128 passed, 3 failed, 0 ignored**, plus **1 clippy error**. Of round 3’s 24 failing tests, 22 now pass. O1/R2-17 remains open: the fuzz test still fails its timing assertion.

The runtime cases below are confirmed by source tracing; they were not executed locally.

## Findings

1. **High — coarse timestamps can conceal a new protected SSH alias.**  
   File: [gate.rs:339](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/gate.rs:339).

   **Failing case:** on a filesystem with second-resolution timestamps and block-sized directory storage, such as ext2, build the cache with an empty `~/.ssh`. Within the same timestamp tick, add `~/.ssh/private_alias → /vault/key`. Adding this symlink can leave `.ssh`’s inode, link count, mode, size, mtime and ctime unchanged. The new entry has no recorded stamp.

   A subsequent `Read /vault/key` can Allow using the cached set; a fresh build records the file’s protected identity and HardDenies. Likewise, an approval for `Write /vault/key` can redeem after the link is added, although fresh evaluation would block it. Resolving `/vault/key` afresh cannot recover the missing protected identity.

   **Fix:** disable reuse where reliable invalidation cannot be established, and rebuild at redemption. The handoff’s stated limit has no recorded exception to §5/D-145.

2. **High — transient builder failures are cached after they recover.**  
   File: [gate.rs:349](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/gate.rs:349).

   **Failing case:** `~/.ssh/private_alias → /vault/key` already exists. During the first build, descriptor exhaustion makes directory opens fail with `EMFILE`, while metadata calls still succeed. The builder returns `Ok(ProtectedSet)` containing identity gaps, so this incomplete result is cached.

   Release the descriptors without changing the filesystem. Every metadata stamp still matches, so later checks reuse the incomplete set. A fresh build would discover `/vault/key` and HardDeny; the cached result remains Unread, allowing FullAccess or redemption of an approved Ask.

   **Fix:** record operation outcomes and refuse to cache builds affected by transient I/O failures. Checking only whether the builder returned `Err(Exhausted)` is insufficient.

3. **Medium — call-wide hooks mix facts belonging to different units.**  
   Files: [evaluate.rs:830](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:830), [deny.rs:1393](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:1393).

   **Failing cases:**

   - From home, run `grep .npmrc README.md; cd proj && cat .npmrc`, with an ordinary `proj/.npmrc`. The second unit puts `.npmrc` in `path_words`, removing the first unit’s pattern exclusion. The grep pattern then produces a false credential HardDeny.
   - Run `cat link/subdir; cd proj && rm -rf link/subdir`, where the first `link` resolves outside home and `proj/link/subdir` is an ordinary directory inside home. The canonical map supplies both resolutions to `rm`, producing a false recursive-delete HardDeny. Dev’s aligned resolutions belong to individual uses.

   FullAccess should Allow both cases.

   **Fix:** associate roles, quoting and canonical resolutions with their unit and operand occurrence, preserving that association through restored readings.

4. **Medium — attached non-path flag values still become credential paths.**  
   Files: [evaluate.rs:806](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:806), [words.rs:638](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/words.rs:638).

   **Failing case:** from home, `grep --regexp=.npmrc README.md` or `grep -e.npmrc README.md`.

   P3 recognizes these attached pattern values but marks their whole argv word `Flag`. `command_hooks` records no non-path exclusion. Restored extraction subsequently emits `.npmrc` as a path and HardDenies it. These are the same pattern semantics that §6/§11 item 9 requires excluding.

   **Fix:** carry the recognized attached value’s role into restored extraction, including short-option clusters and `--name=value`.

5. **Medium — mixed quoting loses byte-level glob provenance.**  
   File: [evaluate.rs:798](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate.rs:798).

   **Failing case:** create ordinary `home/.npmr?notes` alongside `home/.npmrc`, then run `cat '.npmr?'*`.

   Only `*` expands. P2 correctly selects `.npmr?notes`. The hook sees one unquoted glob character and permits restored matching to interpret the quoted `?` as syntax too. Its cooked `.npmr?*` matches the `.npmrc` probe and falsely HardDenies. FullAccess should Allow.

   **Fix:** preserve provenance for each glob byte, rather than classifying the entire word as quoted or unquoted.

6. **Medium — the new tree-prefix matcher invents hits without filesystem reachability.**  
   File: [deny.rs:491](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/v4/evaluate/dev/deny.rs:491).

   **Failing case:** configure `home/.local/share/atrium` as a data directory, with no `missing` child. Run:

   ```sh
   cat ~/.local/sh?re/atrium/missing
   ```

   There is no glob match. Dev’s filesystem expansion returns no target, and its existing probes do not match the trailing `missing`. The new `tree_glob_hit` checks only the leading components and produces `atrium-self`.

   FullAccess should Allow this unmatched spelling. This changes dev’s matching beyond D-178’s permitted restoration seams.

   **Fix:** use established filesystem matches for this reach check; retain dev’s existing probe matching separately.

7. **Medium — linked-folder test migrations contradict restored dev behavior.**  
   Files: [adversarial_regression.rs:995](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/tests/adversarial_regression.rs:995), [adversarial_regression.rs:1836](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/tests/adversarial_regression.rs:1836).

   **Failing case:** the existing fixture has `~/.ssh/work → ~/vault/work`. Its `cp -R vault /tmp/exfil` row expects Ask, although dev hard-denied this recursive reach and round 4 restores that check.

   D-141’s omission of a tool from the exact Search table does not cancel §2’s best-effort HardDeny. The same unsupported migration appears in the ancestor-glob `home_ask` rows.

   Both affected test functions fail in the orchestrator’s round 4 run.

   **Fix:** restore dev’s HardDeny expectations for these readings, with citations to §2/D-178. Preserve genuine variant-only cases separately.

8. **Low — cache instrumentation bypasses filesystem and allocation budgets.**  
   Files: [gate.rs:207](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/gate.rs:207), [gate.rs:334](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/gate.rs:334).

   **Failing budget case:** warm a cache entry, then call `protected_set_cached` with a zero compute/allocation budget. It performs metadata calls, clones the key and protected set, and returns `Ok`.

   On a miss, `Recording::note` likewise performs metadata I/O and allocates before the wrapped resolver charges anything—even when that resolver immediately rejects the operation. These are new §8 violations, independent of the repaired `raw_words` allocation finding.

   **Fix:** precharge stamps, recording storage, key copies and set copies against the appropriate budgets and filesystem caps.

9. **Low — the new cache key fails required clippy verification.**  
   File: [gate.rs:296](/home/rodrigo/atrium-wt/M1-41-rev4-p5-integration/crates/atrium-core/src/policy/gate.rs:296).

   **Failing check:** the orchestrator’s `cargo clippy --workspace --all-targets -- -D warnings` rejects `CachedSet::key` with `clippy::type_complexity`.

   **Fix:** introduce a named cache-key type.

**CR-P5-3:** not counted again. Options (a) and (b) are viable alternatives, respectively preserving injection or explicitly removing it. Option (c) needs correction: `PathResolver` is crate-private, and giving an engine a live filesystem resolver conflicts with the existing pure `PolicyEngine` contract and §5. A public, already-resolved evaluation context would preserve that boundary; otherwise the driver must explicitly approve widening it. The chosen design must also retain Unread and rememberability information.

## Test gaps

**Round 3 findings 1–9:** their cited cases are repaired by inspection.

| Finding | Disposition |
|---|---|
| R3-1 | Closed: checked arithmetic and unsigned absolute value. |
| R3-2 | Cited positional-pattern case closed; new cases in findings 3–4 above. |
| R3-3 | Cited fully quoted case closed; mixed quoting fails finding 5. |
| R3-4 | Cited canonical-delete case closed; cross-unit contamination fails finding 3. |
| R3-5 | Closed: D-145 discovery-gap scope restored. |
| R3-6 | Closed: case-folding inference removed. |
| R3-7 | Closed: fallback orders Thread → Home → Global. |
| R3-8 | Closed: supplementary RHS resolution uses P2’s cwd facts. |
| R3-9 | Cited vector-storage case closed; new cache accounting fails finding 8. |

**Earlier findings, individually:** “closed” refers to the previously cited defect.

| Review 1 | Status | Review 2 | Status |
|---|---|---|---|
| R1-1 | Closed | R2-1 | Closed |
| R1-2 | Closed | R2-2 | Closed |
| R1-3 | Closed/withdrawn | R2-3 | Closed |
| R1-4 | Closed | R2-4 | Closed |
| R1-5 | Closed | R2-5 | Closed |
| R1-6 | Closed by D-176 | R2-6 | Closed |
| R1-7 | Cited amendments corrected; separate issue in finding 7 | R2-7 | Closed |
| R1-8 | Closed | R2-8 | Closed |
| R1-9 | Closed | R2-9 | Closed |
| R1-10 | Old errors closed; new clippy error above | R2-10 | Closed |
| R1-11 | Closed | R2-11 | Closed |
| R1-12 | Cited inaccuracies corrected | R2-12 | Old port removed |
| O1 | Open | R2-13 | Old errors removed |
| — | — | R2-14 | Closed |
| — | — | R2-15 | Closed |
| — | — | R2-16 | Closed |
| — | — | R2-17 | Open with O1 |

The restored handlers cover the 12 cases cited under R2-2/R2-3. Their retained tests have no failures in the current run; the deleted `dev_readings` test is represented by replacement coverage.

Of round 3’s 24 failing tests, **22 pass**. The remaining two are:

- `random_spellings_of_sensitive_paths_are_always_hard_denied`: reaches the elapsed-time assertion, failing its 40-second limit; the suite takes 70.62 seconds.
- `round_6_items_1_and_2_generated_globs_and_readers_reaching_a_linked_folder`: still fails; finding 7 identifies contradictory migrated expectations.

`round_5_blocker_1_searches_and_walkers_reaching_a_folder_linked_into_ssh` is the additional round 4 failure.

The restoration’s original bounds remain, and the claim that K7, K9 parity, ANSI-C decoding and globbed-`cd` resolution were absent at `5c4d154f` is correct. The P1 amendment and P2/P3 wiring changes are justified. D-177’s constructor retains default behavior, and the removed protocol table has no references in protocol bindings or app code.

Add regressions for findings 1–8, especially cache recovery and protected-set changes between approval and redemption. Final comparative timings, macOS verification and the demo remain outstanding in the supplied artifacts.