# M2S1-02-git review, round 4

Codex Sol 6.1, independent review of 91f345d1, 2026-12-15.

**REQUEST CHANGES — 2 Major, 3 Minor, 1 Nit remain.**

Reviewed `91f345d1` relative to `248ab703`, including the brief, current handoff, complete round-3 review, CR-39, D-255, and the specified contract sections. No tracked edits or Git metadata changes were made in the reviewed repository.

All source paths below are relative to `crates/atrium-git/`.

1. **Major — a foreign replacement commit can be returned as ours.**  
   **Location:** `src/commit.rs:448–451`.

   When the commit named by Git is absent from HEAD’s current history, the code assumes a hook amended it and returns any replacement child of `expected_head`.

   **Reproduced:** a timing wrapper ran the real requested commit, then modeled another process resetting to its parent and committing only `other`, with message `foreign`. Atrium returned `Ok(<foreign hash>)`. No amending hook was installed; the returned commit contained none of the requested change.

   **Required correction:** do not infer an amendment solely from a shared parent. Require evidence connecting the replacement to this operation; otherwise return `Unknown`. Add this regression while retaining the legitimate amending-hook test. This violates S5’s attribution promise.

2. **Major — the fatal-filter retry limit silently discards readable files.**  
   **Location:** `src/snapshot.rs:359–375`.

   After 16 individual failures, `break` abandons every pending path in that attribute group, including files the filter can process successfully.

   **Reproduced:** 32 `bad*.dat` files and `zz-good.dat` shared one required filter. The filter failed only for `bad*` and passed other content through. Atrium reported `zz-good.dat` as `+0 −0`, with no hunks and `truncated: false`. Ordinary Git successfully staged its one-line content.

   **Required correction:** preserve readable files when bounding retries. If the comparison cannot be completed within its budget, return an explicit incomplete/error outcome instead of a successful empty diff. Test mixed successes and failures within the **same** filter group. This breaks §8 requirement 3.

3. **Minor — output draining ignores the deadline after leader exit.**  
   **Location:** `src/runner.rs:354–360`.

   Once supervision finishes, draining waits for a separate five-second timeout without selecting the command deadline or cancellation token.

   **Reproduced:** `resolve` with a 100 ms deadline returned `Ok(hash)` after approximately **1.008 seconds**, because a detached one-second process retained its pipe.

   **Required correction:** honor the remaining deadline and cancellation during output draining, while preserving authoritative write outcomes already established. Add a completed-leader/open-pipe regression. This violates S14 and §8 requirement 6.

4. **Minor — the partial-clone test depends on functionality absent from Git 2.39.0.**  
   **Location:** `tests/round3.rs:430–439`.

   The test assumes `GIT_NO_LAZY_FETCH=1` prevents `cat-file -e` from fetching. Git 2.39.0 lacks that guard; its object lookup can fetch the missing blob. See upstream [Git 2.39.0 promisor code](https://raw.githubusercontent.com/git/git/v2.39.0/promisor-remote.c) and [object lookup implementation](https://raw.githubusercontent.com/git/git/v2.39.0/object-file.c).

   **Validation:** removing that variable through a wrapper around current Git reproduced the assertion failure at line 430. This was a capability simulation, **not an actual Git 2.39 run**.

   **Required correction:** inspect local object availability using a method supported by the minimum version, without initiating a fetch.

5. **Minor — three filesystem tests remain incompatible with macOS/APFS.**  
   **Locations:** `tests/m2s1_git.rs:267`, `tests/edge_cases.rs:484`, `tests/round2.rs:469`.

   These tests unconditionally create a filename, worktree directory, or branch ref containing invalid UTF-8, then require creation to succeed. APFS accepts only valid UTF-8 filenames. [Apple’s APFS documentation](https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/APFS_Guide/FAQ/FAQ.html)

   **Evidence:** source inspection and platform documentation; macOS was not run.

   **Required correction:** retain byte-level decoding coverage everywhere, but make filesystem cases conditional on filesystem capability and retain valid-name coverage on macOS.

6. **Nit — the ancestor-safety skip makes `a_hooks_path` fail.**  
   **Locations:** `tests/table.rs:659`, `tests/table.rs:795`.

   `configured` returns early when worktree ancestors are unsafe, but `a_hooks_path` subsequently requires the `post-merge` marker from the skipped work.

   **Reproduced:** both the full suite and an isolated rerun failed on `post-merge`. This sandbox’s root is foreign-owned, triggering the early return.

   **Required correction:** propagate an explicit skip outcome or separate the commit-hook assertions from merge assertions so callers handle skipped setup consistently.

Disposition of **all 17 round-3 findings**:

| # | Candidate result and evidence |
|---|---|
| 1 | Original space/prefix failures addressed by exact pathspec selection; relevant round-4 diff tests passed. |
| 2 | Addressed by hunk line-count parsing; parser and header-like-content tests passed. |
| 3 | Original intervening-parent race addressed; attribution remains incomplete under finding 1 above. |
| 4 | Addressed: completeness proof accepts failed post-checkout hooks. Unit tests also reject failed/killed checkouts. |
| 5 | Original deletion/count failures addressed; same-filter fallback regression remains under finding 2. |
| 6 | Addressed through Git’s deletion classification; unreadable-folder and assume-unchanged tests passed. |
| 7 | Addressed: already-merged branches produce a preview blocker; both merge modes tested. |
| 8 | Addressed: successful merges may lie below hook commits on first-parent history; both modes tested. |
| 9 | Addressed: raw commit-message reading, `stripspace`, and byte-preserving path comparison; targeted tests passed. |
| 10 | Addressed: failed/prewrite-race cleanup removes remaining owned intent-to-add entries and preserves foreign staged content. Targeted tests passed. |
| 11 | Direct common-directory checks address the code defect; discovery tests passed. Add/remove integration self-skipped here because of ancestor ownership. |
| 12 | Addressed: subreaper test moved into its own binary; that binary and unit tests passed. |
| 13 | Addressed: selection checks both replacement directions; staged/unstaged and failure-restoration cases passed. |
| 14 | Addressed: explicit fast-forward target-branch test and child-process inherited-environment probes passed. |
| 15 | Addressed: missing main checkout becomes `Precondition`; targeted test passed. |
| 16 | Addressed in frozen S5: command wording matches the private pathspec-file implementation. |
| 17 | Addressed in frozen S5: cleanup comparison and hook-change limitations are specified. |

Verification performed on **Linux, Git 2.56.1, Rust 1.99.1**, with four build jobs and the worktree’s own target:

- Formatting and offline, locked `atrium-git` clippy passed.
- Offline, locked crate suite: **203 passed, 1 failed, 0 ignored**. The failure is finding 6.
- Independent isolated probes reproduced findings 1–3; a hook-failure control confirmed index cleanup.
- Git 2.39 compatibility was inspected and its missing capability simulated. macOS compatibility was inspected.
- Integration, native macOS, and actual Git 2.39 execution were not run.

The inspected and exercised S3/S4/S6/S7/S9/S13/S18 paths revealed no additional runtime findings. S5 attribution, diff correctness, deadline handling, and the identified test defects prevent approval.

Orchestrator follow-up. CI 49625606570 passed on Linux and failed on macOS. The shared supervisor failures are tracked with #4.
