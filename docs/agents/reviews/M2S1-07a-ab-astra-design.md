# M2S1-07a design analysis, worktrees and git

**Recommendation: escalate before another implementation round.** The daemon can fix much of this, but two essential guarantees require cooperation from `atrium-git`. They are ownership at the point of mutation and exclusion of process starts during shutdown.

I examined HEAD `db0330d1`, including the changes since `.review-r3.md`, and ran isolated experiments with Git 2.56.1 on Linux. I removed the scratch repositories. No tracked files changed. I did not build or run the Rust tests.

## 1. What keeps going wrong

Three distinctions are missing from the design.

- **Identity and location.** A path, branch name, current tip or valid backlink tells us what is there now. None establishes continuity with what Atrium created.
- **Observation and authorization.** A successful check is carried across waits, store transactions and further Git commands. By the time the mutation starts, both the evidence and the permission may have expired.
- **Outcome and recovery evidence.** A clean index, a finished operation or a failed worktree creation can still leave work to recover. Finishing the record currently destroys information needed to do that safely.

Put these decisions in three shared mechanisms. Give each checkout a verified identity, each operation an explicit admission decision, and each interrupted write a durable recovery obligation. Avoid separate approximations in creation, removal, refresh and recovery.

## 2. What the Git experiments establish

I used synthetic commit objects, private Git configuration and real worktree and ref commands.

| Experiment | Observed result |
|---|---|
| Marker inside the linked worktree's actual administrative directory | Survived `worktree move`, manual movement followed by `repair`, movement of the main repository followed by repair, and `gc`. |
| `worktree remove` and add again, or `prune --expire=now` and add again | The administrative directory name could be reused. Its marker disappeared. |
| Remove only the linked `.git` file, prune, then add into the same empty directory | The directory and its extended attribute survived. The registration marker disappeared. |
| Copy the linked `.git` file | Git accepted the copy. At the original path even the backlink matched. The replacement directory lacked the original attribute. |
| `worktree add --lock --reason <id>` | The reason was present inside `post-checkout`, including when the hook exited 17. A single `--force` removal and ordinary movement were refused until unlock. |
| `branch.<name>.atrium-id` | `branch -m` moved it, `-D` removed it, and recreation under the old name lacked it. `-f` and `checkout -B` retained it. |
| `branch -c/-C` | Copied the config and reflog, including a creation token. Copying back and deleting the other branch defeated a uniqueness check. |
| `update-ref -d`, the deletion mechanism Atrium uses | Removed the reflog but left the config key. A replacement branch inherited the key. |
| `clone` versus filesystem copy | Clone omitted the private markers and branch config. Filesystem copying preserved them, including directory extended attributes when copied with metadata. |

I also created a branch with `update-ref --create-reflog --no-deref -m "atrium-id <id>" <ref> <oid> <zero>`. A competing creation at the same tip failed. The first reflog entry contained exactly the requested token. Ordinary `gc` retained that entry but rewrote the log file, losing an attribute on the log itself. Explicit reflog expiry removed the evidence.

Copies and renames added reflog entries whose old and new OIDs were equal. Tip-changing `-f` and `checkout -B` recorded resets. Same-tip resets made no observable transition.

**The proposed registration marker is useful. The proposed branch config key is insufficient.** In particular, Atrium's own deletion would leave stale authority behind.

## 3. Ownership and removal

### Repository, folder and registration

**(a)** Introduce one verifier under `crates/atrium-daemon/src/worktrees/`, sharing the descriptor-relative checks in `workspaces/config.rs`. Use it in discovery, refresh, previews, Git operations, session placement, checks and recovery.

**(a/b)** Bind three independent pieces of evidence.

1. On explicit root registration, create a private, versioned file keyed by `RootId` in the verified common Git directory. Bind it to the observed main and common directory identities. Verify the root even when the linked folder is gone.
2. Create the Owned leaf with a directory extended attribute containing `WorktreeId`. Use a private temporary sibling, mark its open descriptor, publish without replacement, and persist its existing `LeafId` before Git runs. This keeps the leaf empty. Retain both the attribute and `LeafId` checks for its lifetime.
3. Use `worktree add --lock --reason <unique-id>`. Check the exact reason, leaf, branch, index, common directory, gitfile and reciprocal backlink. Create a durable private marker inside the actual administrative directory, then unlock and verify normal CR-39 completion. A complete checkout after a failing hook still succeeds.

Use bounded, no-follow, exclusive marker creation and descriptor-relative reads. Never derive the administrative directory name from the slug. Reopen the path and compare it with pinned descriptors after waits.

A crash before the registration marker and unlock leaves an uncertain creation. Leave it `Failed` for inspection. Do not automatically unlock or adopt it. A complete marked registration can be recovered.

Main and Discovered need registration continuity too. Give a newly observed checkout a distinct administrative marker recording its ID and observed folder identity. Validate the registration before writing any marker. Never give these records deletion authority. Never promote an existing unmatched record to `Ready` through a path join in `workspaces/discovery.rs`.

There are no released legacy records. Refuse destructive use of unmarked records, including seeded old recovery intents. Allow explicit fresh registration as Main or Discovered. A moved repository can be registered at its new location. An intact repository returned to its original location works immediately. A restore that changes identity needs fresh registration and loses automatic deletion authority. Preserve the old record until the user explicitly disposes of it.

**Remove the birth-time rule entirely.** Slow creation and unavailable birth times become irrelevant. Issue #68's proposed `LeafId` birth time is unnecessary. If the filesystem cannot store the chosen directory attribute, refuse Owned creation there with a specific explanation. Test that limitation separately from missing birth times.

### Branch

**(b)** Use the forced creation reflog entry above as the branch's creation witness. Keep `WorktreeRecord.branch` as the original name, independently of the branch currently displayed.

For the initial implementation, support automatic deletion only where a bounded, no-follow read of the files-backend branch reflog proves continuity. Require the initial zero-to-base transition with the exact token and an uninterrupted OID chain ending at the recorded removal tip. Accept ordinary commit transitions. Refuse copies, rename transitions, resets, discontinuities and unfamiliar transitions. Missing, expired, oversized or unsupported logs lose deletion authority. Do not persist or display reflog messages.

This deliberately sacrifices some automatic deletion after rebases, long retention periods and unusual Git operations. The checkout remains usable. I would take that cut before designing a general branch history interpreter or introducing another confirmation protocol.

### Exact removal rule

**(a/b)** Under `RootWrite`, require Owned, idle, unblocked, matching root, leaf and registration, and explicit discard permission if dirty. An agent may switch or rename branches. Neither action changes ownership of the folder. Never follow a renamed branch to delete it.

- `Keep` removes only the verified checkout.
- `Force` additionally requires the original direct branch, creation witness, recorded tip and absence from every checkout. It waives ancestry alone.
- `IfMerged` adds the test below.

Proven absence permits completing an interrupted step. A replaced folder, unverifiable repository, ambiguous registration or lookup failure stops destructive work. A missing folder with a surviving registration requires manual resolution. Never prune. Recovery never repeats recursive removal of a present checkout. Creation rollback requires durable `branch_created`, the original base tip and the same ownership proof.

If the folder went but requested branch deletion failed, retain `Failed` and say exactly what remains. Permit an explicit `Keep` to finish forgetting the record.

### Threat boundary

Ordinary Git commands, restores, directory replacement, copied gitfiles and metadata-preserving copies are plausible accidents. S7 must resist detectable replacements even when nobody intended harm.

A writer with the same account can deliberately forge markers or edit reflogs. A sufficiently faithful metadata replay can also happen through restoration. No repository-local marker proves uniqueness against either. S3 already acknowledges external Git concurrency. Clarify this boundary in S7 and refuse every observable inconsistency.

## 4. `IfMerged` means merged into Main

**(a/b/c)** Use the distinct, direct local branch currently checked out in Main at deletion. Require its fully qualified name and OID. Detached, unborn, symbolic, self-referential or ambiguous destinations preserve the source. The Changes base has no deletion authority.

Test ancestry of the **recorded source OID** against the observed destination OID. `git branch --merged <destination-oid> --list <source>` can return the exact ref and object name under S9. Require both to match.

Delete through one `update-ref --stdin` transaction verifying the destination OID and deleting the source at its expected OID, with no dereferencing. I reproduced rejection after destination movement. I also reproduced acceptance of a symbolic destination pointing to the source, leaving a dangling alias. Reject aliases explicitly. The separately filed symbolic-ref fixes remain dependencies.

## 5. The last moment

### Command admission (a)

HEAD has `commands.rs::Decision`, absent from the reviewed revision. Extend its principle to every long operation, including creation nested in `start_in`.

Prepare the reply and reservation, then arbitrate expiry and acceptance once under a shared synchronization primitive using the absolute monotonic deadline. The winning acceptance owns the prepared response and the operation. A timeout winner cancels all pending starts. Avoid the current unbounded wait for a result after `act()`.

Submitted store writes still drain. Store reservations inertly until acceptance. In particular, a provisional `Removing` row must have no actionable `Remove` intent. Arm it only after acceptance. Otherwise a crash after a timeout can turn into deletion during recovery.

### Mutation admission (a/b)

`blocks.rs::Recorder.intent` is too early. In `atrium-git/src/runner.rs`, make the final admission occur **after durable intent and immediately around `spawn_recorded`**. Use the original cancellation source as well as the runner's private cancellation.

- Revalidate the pinned checkout and registration after asynchronous preflight and recording. Check the leaf again at `unlinkat` and immediately before add or remove.
- In `commit.rs`, recheck expected HEAD before intent-to-add and again before commit. Preserve existing cleanup and attribution rules.
- In `push.rs` and `merge.rs`, retain locked spec recomputation and check preview expiry at the primary mutation's final admission. Expiry after an admitted start does not cancel cleanup or upstream installation.
- Reject a denied start as never started, retire its intent, and never abort a merge that did not start.

Serialize actual spawn with the transition to Stopping and final closure using one short synchronous gate. Do no disk inspection or asynchronous work while holding it. Stopping admits only explicit cleanup under a live write guard. Closed admits nothing. Close the checks runner's existing spawn gate before returning from `stop_all`, even on timeout.

Track late intent disposition through shutdown. A cancellation token forwarded by a scheduled future and a one-second attempt to acquire Edit cannot establish exclusion.

Git still resolves paths after spawn. External replacement during Git execution, hooks and a kernel spawn that itself hangs remain outside what this design can make atomic or strictly time-bounded.

## 6. Remaining rules and owners

**Locks and recovery, 10–11 (a/b).** `worktrees/locks.rs` must scan every potentially interrupted writer independently of `cleaned` and operation recency, including relevant common refs and checkout locks. Preserve durable operation or intent evidence until blocks are stored, respecting §8's recovery order and history pruning. Only proven absence clears a lock or branch obligation. I reproduced `show-ref --verify --quiet` returning 1 for missing, malformed and dangling refs, so require stronger absence verification under the write lock.

**Attribution, 12 (a).** Build each process owner from the actual working directory, including Main for merge preparation, base resolution and repository inspection. Keep the logical operation's write scope separate and test both retirement blocks independently.

**Disk inspection, 13 (a/b).** Replace `discovery::probe`'s unconditional blocking join with bounded, cancellable inspection. Move synchronous Git metadata work off runtime workers, release Edit before inspection, and abandon only pure reads owning no daemon state or command permits. Mutations and subprocess cleanup retain their guards until completion.

**Export, 14 (c, ownership exception).** Remove the global `run_to_end` timeout introduced by this branch and isolate disposable reads from the runtime's mutating blocking jobs. Restore the M1 export and service-job drain. Private publication is useful further hardening, but I disagree with R3 that a new export implementation is necessary to undo this regression.

**Credentials, 8 (a).** Never show or persist push stderr, including during preparation and revalidation. `git_ops/outcome.rs` should generate fixed messages from structured outcomes and exit codes, preserve S4 uncertainty, and expose only a sanitized URL. Retire substring redaction.

**Sizes, 15 (a/b).** Share JSON string-size accounting including quotes and escapes across admission and output construction. Reject oversized semantic inputs, omit and count collection items, and refuse unrepresentable single results. Preserve explicit character and exact-file-byte limits.

## 7. Escalation scope

Everything marked **(a)** belongs in #9's existing daemon modules and tests.

**(b) Required `atrium-git` additions**, with existing method signatures otherwise retained:

```rust
pub enum Step {
    Read, CreateBranch, AddWorktree, RemoveWorktree,
    DeleteBranch, Index, Commit, Push, Merge, Pr, Cleanup,
}

pub trait Permit {}

pub trait Admission: Send + Sync {
    fn owner(&self, ctx: &GitCtx, cwd: &Path)
        -> Result<ProcessOwner, GitError>;

    fn enter(&self, ctx: &GitCtx, cwd: &Path, step: Step)
        -> Result<Box<dyn Permit + '_>, GitError>;
}

impl Git {
    pub fn guarded(&self, id: Option<WorktreeId>,
        admission: Arc<dyn Admission>) -> Self;

    pub async fn local_tip(&self, ctx: &GitCtx,
        repo: &Repo, branch: &str)
        -> Result<Option<String>, GitError>;
}
```

Preserve the guard through `Git::owned`. The ID enables marked creation and deletion. `local_tip` returns `None` only on proven absence. The runner, worktree, ref transaction, commit and disk changes are required before #9 can honestly merge. Git-side size checks can follow if daemon checks cover every boundary. **No `atrium-core` change is required.**

**(c) Proposed exact contract additions**

- **§3.5, required.** Add the declarations above. “The runner acquires an admission permit after recording intent and holds it through process creation. A refused start clears its intent.”
- **S7, required.** “Atrium binds each repository, checkout, linked registration and created branch to persistent identity evidence. Missing or inconsistent evidence never authorizes deletion. Ownership excludes deliberate alteration or indistinguishable replay of that evidence and external changes after the final check.”
- **S7, required.** “`IfMerged` requires the recorded source tip to be an ancestor of the tip of a distinct direct local branch checked out in Main at deletion. Both tips are verified in the deletion transaction. `Force` waives only ancestry.”
- **S9, required for this design.** “Automatic discovery and recovery may inspect Atrium identity metadata and bounded branch reflog continuity evidence, and may establish registration markers for newly discovered checkouts. They never adopt missing ownership evidence.”
- **S14, clarification, can merge without it if existing decoded-path tests remain authoritative.** “`FileId` is limited to `MAX_PATH_BYTES` decoded path bytes. `MAX_NAME_CHARS` counts characters and configuration limits count original file bytes.”
- **§2, required unless the orchestrator performs the backout.** “M2S1-07a may revert its runtime shutdown changes in `atrium-daemon/src/main.rs` and `lib.rs` and adjust its own regression fixtures for the revised ownership rules.”

## 8. Order for one implementer

Write the failing tests first. Use deterministic barriers, private Git configuration and socket-visible assertions.

| Order | New regression tests |
|---|---|
| 1. Admission and shutdown | `deadline_wins_during_initial_store`, `expired_reservation_cannot_recover`, `closed_between_intent_and_spawn`, `preview_expires_during_git_revalidation` |
| 2. Identity and placement | `same_leaf_new_registration`, `replacement_after_final_list`, `copied_gitfile_same_path`, `foreign_root_with_missing_leaf`, `slow_creation_without_birth_time`, `discovery_never_rebinds_an_id` |
| 3. Branch deletion | `rename_recreate_same_and_different_tip`, `copied_branch_keeps_no_authority`, `expired_reflog_preserves_branch`, `changes_base_cannot_authorize_deletion`, `destination_moves_before_transaction` |
| 4. Recovery and boundaries | `cleaned_write_can_leave_locks`, `older_interrupted_writer_survives_pruning`, `lookup_error_keeps_record`, `merge_probe_blocks_main`, `stalled_probe_releases_registration`, `shutdown_drains_export`, `decoded_push_secret_never_persists`, `escaped_semantic_boundaries` |

Keep `s7_crash_at_each_create_and_remove_step`, `s9_no_content_read_without_user_action` and `req6_recovery_order`, using genuine marked fixtures. Retire the birth-window assertions, artificial record ageing, stderr-preservation expectations and Edit-specific shutdown assertion with explicit test-change approval.

Run the safety mutations again, including disconnected cleanup tokens, and verify each selected test actually ran. Git 2.39 and macOS remain necessary compatibility checks.

The useful cut is conservative deletion. Leave uncertain branches and partial creations for the user. Do not cut the final spawn gate, durable recovery evidence or checkout identity checks. Those are the foundations the previous rounds kept trying to approximate.