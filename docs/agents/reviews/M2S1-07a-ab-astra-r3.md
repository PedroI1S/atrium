# M2S1-07a review, stages A and B, round 3

**Reviewer** — GPT-6.3 Astra via Codex
**Commit** — `697f6b75aa517bd4527af24b6ccf52c915113479`
**Verdict — request changes**

I reproduced deletion of uncommitted files from a replacement checkout, deletion of branches containing the user's only reference to a commit, a commit in the wrong checkout, and a push after the client received `DeadlineExceeded`.

There is also a shutdown race. With a scheduling gate immediately before Git's final cancellation check, a push process started **after the entire 60-second workspace shutdown had finished**.

The rework fixes many of the earlier examples. The broader safety guarantees remain open.

## Earlier findings

“Mutation caught” below means I put the defect back in the disposable copy and observed the corresponding regression test fail. I grouped independent mutations in some runs.

| Review | Finding | State at HEAD |
|---|---|---|
| A r2 #1 | Absolute deadlines for `RootWrite`, Edit, registration and config | **Partial.** The root-lock regression is fixed, mutation caught. A fresh deadline inserted before registration's final Edit survived all 167 focused tests. See 6 and 13. |
| A r2 #2 | Stop interrupts command waits | **Partial.** `before`, `disk`, registration, root and Edit waits now observe cancellation. Mutation caught. `discovery::probe` still escapes this mechanism. See 13. |
| A r2 #3 | Already-recorded worktrees counted as omitted on read-only recovery | **Fixed.** Mutation caught by `a_stored_tree_whose_update_found_the_disk_full_isnt_omitted`. |
| B r1 #1 | Two operations sharing a `Tracked` key | **Fixed.** Per-operation numbers and correct drop accounting. Mutation caught. |
| B r1 #2 | Writes starting during Stopping | **Open.** Immediate cancellation fixes the earlier delayed-cancellation example, mutation caught. A later scheduling point still permits a spawn. See 9. |
| B r1 #3 | Credentials crossing the stderr cut | **Partial.** Literal and partial literal credentials are removed before cutting. The socket test now exercises its hook, mutation caught. Decoded credentials still leak. See 8. |
| B r1 #4 | Missed locks and swallowed branch-deletion failures | **Partial.** The additional branch, HEAD and remote candidates and explicit deletion-error paths are real improvements. Removing the HEAD lookup failed its test. See 10 and 11. |
| B r1 #5 | Checkout symlink redirects operations | **Partial.** Leaf symlink rejection and Git's backlink check fix the original examples. Removing the backlink check failed its test. A valid replacement registration passes. See 1 and 5. |
| B r1 #6 | Removal while a read process exists | **Fixed for correctly attributed processes.** Removing the process-row check failed the socket test. Subsequent read admission also checks worktree state. See 12 for attribution. |
| B r1 #7 | Raw-byte stderr truncation | **Fixed.** Shared JSON accounting, mutation caught. Semantic limits remain a separate problem. |
| B r1 #8 | Missing S7, S9, S18 and merge-preview tests | **Mostly fixed.** The new cases exercise real recovery deletions, textconv configuration, orphan history and merge previews. Enabling deletion hooks failed S9. Other-owner ancestors still lack the requested daemon test. |
| B r1 #9 | Option-shaped branch prefix | **Fixed.** Removing the short-name check failed the socket test. |
| B r1 #10 | Closing without Edit and overdue cleanup cancellation | **Partial.** Removing the close synchronization failed its unit test. Disconnecting all four daemon cleanup contexts from the shared token survived the focused suite. The final spawn remains unsynchronized. See 9. |

The earlier A round-1 closures reported in round 2 remain broadly supported by inspection and the passing focused tests, including concurrent shutdown, pinned gitfile reads, config trust revalidation, read-only recovery, terminal ordering, caps, and workspace-rule storage. The deferred phase and operation-admission items now have implementations. I found no regression in the dedicated PR recorder scope.

The smaller B remarks about checking expiry before and after the lock, and refusing a formerly safety-blocked preview, are addressed. Mutating the latter two checks failed their tests. Expiry during revalidation is still open.

## New findings

### 1. Critical — Removal can destroy a different checkout without inode reuse

`crates/atrium-daemon/src/worktrees/remove.rs:30-47,263-266`
`crates/atrium-daemon/src/worktrees.rs:301-343`
`crates/atrium-git/src/worktree.rs:270-289`

**Reproduced twice**, through the socket.

1. Create an owned worktree. During removal, pause the second `git worktree list`, after the locked leaf inspection. Rename the directory aside, create a different directory at its path, copy the `.git` pointer and put an uncommitted user file inside. I asserted that the two inodes differed. Release Git. Removal reported success and deleted the user file.
2. Leave the original directory itself in place. Move its contents aside, prune the registration, and add a fresh worktree on a user-created branch in that empty directory within the birth window. Add an uncommitted file. Removal with `discard_changes` deleted the new checkout and its file.

The second case requires neither a race during removal nor reuse of a freed inode. The first passes an earlier birth time to `registered_here` after an intervening await. The final Git method checks repository membership and registration by path without receiving the stored leaf identity.

**Contract.** S7 requires the *current* folder's `LeafId` to equal the stored one and forbids touching what Atrium did not make.

**Fix.** Persist a durable identity for the registration as well as the leaf. Carry the expected identity into the final destructive operation, retain pinned directory handles across waits and revalidate at the mutation boundary. Refuse uncertain ownership. A recorded leaf birth time alone will not close the second case. Apply the same principle to `create.rs:347-371`, where another empty folder can replace the saved leaf before `add_worktree`.

### 2. Critical — A stale worktree record can delete a branch in another repository

`crates/atrium-daemon/src/worktrees/remove.rs:31-57,174-181,325-365`
`crates/atrium-daemon/src/worktrees.rs:347-370`

**Reproduced.** Move the original main and linked checkout away. Initialize an unrelated repository at the original main path with a branch named `atrium/mine`. Remove the old worktree ID with `Force`.

The new repository lost its `atrium/mine` branch. The daemon reported success.

When the linked folder is gone, the path comparison in `entries` accepts the new main. The daemon then obtains its expected branch tip from that new repository.

**Contract.** S7 says Atrium never removes a branch it didn't create. Recovery must act only on the record's own resources.

**Fix.** Bind the registered root to a durable repository identity and verify it before destructive actions, including the absent-folder and recovery paths. When ownership cannot be established, keep the branch and report the uncertainty.

### 3. Critical — Renaming and recreating a branch at a different commit defeats ownership

`crates/atrium-daemon/src/worktrees/remove.rs:174-196,325-365`
`crates/atrium-daemon/src/worktrees.rs:642-650`
`crates/atrium-daemon/src/workspaces/discovery.rs:251-256`

**Reproduced.** Rename Atrium's original branch, create a new branch under the old name, commit unique work to it and switch back to the renamed branch. Remove the owned checkout with `Force`.

`git branch --contains <unique-commit>` returned no branch afterward.

The handoff describes ambiguity when the replacement has the same name **and the same commit**. The implementation also accepts a different commit. It captures the replacement branch's current tip at removal and protects that value against subsequent movement.

**Contract.** S7 forbids deletion of a branch Atrium didn't create and binds deletion to the recorded tip.

**Fix.** Require evidence of continuity between branch creation and deletion. When a rename, switch or replacement makes ownership ambiguous, preserve the branch. If stronger persistent identity or a separate explicit confirmation is needed, raise a contract change.

### 4. High — `IfMerged` can delete the only branch containing unmerged work

`crates/atrium-daemon/src/worktrees.rs:532-548`
`crates/atrium-daemon/src/worktrees/remove.rs:342-365`

**Reproduced.** Commit unique work on `atrium/mine`. Set the Changes base to `atrium/mine` itself. Request removal with `discard_changes: false` and `IfMerged`.

The operation succeeded and no branch contained the unique commit afterward. The merge test compared the branch with itself.

**Contract.** §3.4 distinguishes `IfMerged` from `Force`. S3 requires branch deletion to reflect the user's request. S18 permits changing the comparison base for Changes.

**Fix.** Require a distinct, surviving destination ref for conditional deletion. Reject self-comparisons and aliases, and preserve the branch if a comparison destination cannot be established. The contract should clarify the relationship between a user-selected diff base and deletion authority.

### 5. High — A commit can land in a replacement worktree at the old path

`crates/atrium-daemon/src/git_ops.rs:361-366`
`crates/atrium-daemon/src/worktrees.rs:181-215,232-240,606-615`

**Reproduced.** Use `git worktree move` to move Atrium's checkout away. Create another linked checkout on a different branch at the same HEAD, then move that checkout into the old location using Git. Modify a file and submit `Commit` using the original worktree ID and expected HEAD.

The daemon returned `Committed` and advanced the foreign branch.

The replacement has a completely valid backlink. The new test exercises a stale backlink, which is a different condition. Ordinary `Ready` operations never compare the current leaf to the stored `LeafId`. Refresh and discovery can also accept this replacement.

**Contract.** S5 commits the selected files in the requested worktree. S3 requires the requested write, and S7 distinguishes owned and discovered checkouts.

**Fix.** Verify checkout identity for every operation and preview, including refresh and discovery. Check the persisted leaf for owned worktrees and a stable registration identity for all checkouts. Permit an agent to switch branches within the same checkout.

### 6. High — A push can start after the command returned `DeadlineExceeded`

`crates/atrium-daemon/src/workspaces.rs:417-434`
`crates/atrium-daemon/src/git_ops.rs:406-423,807-816`
`crates/atrium-daemon/src/worktrees/create.rs:233-238`
`crates/atrium-daemon/src/worktrees/remove.rs:189-214`

**Reproduced with unmodified production sources.** Delay the store writer during the initial operation write for 8.6 seconds. The socket answered `DeadlineExceeded`. The writer then completed and the previously empty remote acquired `dev`.

The timeout abandons the task handle. The task can finish storing `Running` and launch the operation after the caller has already received the deadline error and no operation ID.

**Contract.** S14 says that past `COMMAND_DEADLINE` subprocesses are cancelled and the answer is `DeadlineExceeded`. The brief requires long writes to return their initial response at once.

**Fix.** Link command expiry to admission of the long operation. A submitted transaction must still finish safely, but once its deadline has passed, persist a terminal refusal without launching the mutation. Cover commit, push, merge, PR, creation and removal.

### 7. Medium — A preview can expire during locked revalidation and still execute

`crates/atrium-daemon/src/git_ops.rs:845-860,896-902,930-937`

**Reproduced with unmodified production sources.** Set a two-second preview lifetime and pause the first locked `remote get-url` until the preview expires. Release it. The result was `Pushed { upstream_set: true }`.

The expiry checks bracket acquisition of the root lock. Recomputing the spec and the Git crate's additional revalidation happen afterward.

**Contract.** S3 says an ID expires after `PREVIEW_TTL` and requires revalidation before running.

**Fix.** Carry the expiry through revalidation and check it at final write admission. Apply the same rule to merge. An already-started write should retain its normal execution and cleanup semantics.

### 8. High — Decoded push credentials reach stored and displayed errors

`crates/atrium-daemon/src/git_ops/outcome.rs:151-168`
`crates/atrium-daemon/src/git_ops.rs:898-907,485-514`

**Reproduced with unmodified production sources.** Use `ssh://me%3Asecret@host.invalid/a` and a local SSH stand-in that reports its first argument on stderr. Git supplied the decoded form. The operation's `Failed.message` contained `me:secret@host.invalid`.

The redactor recognizes the literal URL substring and its suffixes. It misses the decoded representation.

**Contract.** S4 requires the unredacted URL to stay in the daemon and says Atrium never stores credentials.

**Fix.** Avoid forwarding arbitrary transport stderr when it might contain authentication material. Sanitize raw and decoded representations before truncation and persistence. Add the decoded example to both socket and stored-history tests.

### 9. High — A process can start after Stopping and after `stop_all`

`crates/atrium-daemon/src/blocks.rs:174-185,247-266`
`crates/atrium-daemon/src/workspaces.rs:579-610`
`crates/atrium-daemon/src/lib.rs:735-748`
`crates/atrium-git/src/runner.rs:254-278,454-479`

**Reproduced with scheduling instrumentation.** I inserted a gate after the push intent returned and immediately before the existing final cancellation check. In one run I released it after `daemon.stop(true)`. In another I waited for `daemon.served()` to return after the real 60-second timeout, then released it.

In both cases `spawn_recorded` returned a child. The remote remained empty.

`operation` substitutes a private token and forwards cancellation through an asynchronous `select!`. A task paused inside the work future can resume before that forwarding runs. The daemon's Edit lock serializes recording, while the actual spawn happens afterward. The one-second attempt to reacquire Edit also permits closing on timeout without holding the guard.

**Contract.** S13 requires controlled process admission and cleanup. The brief requires shutdown within bounds. The stated phase rule promises no starts after workspace shutdown.

**Fix.** Synchronize the actual start boundary with stop and close. Give the runner immediate visibility of shared cancellation, distinguish cleanup admission from normal writes, and make closure exclude outstanding spawn permissions. Test this scheduling point with an explicit barrier.

### 10. High — Interrupted writes can leave lock files without blocks

`crates/atrium-daemon/src/git_ops.rs:473-483,531-543`
`crates/atrium-daemon/src/worktrees/locks.rs:56-75,176-215`
`crates/atrium-daemon/src/worktrees.rs:444-466`

**Reproduced with unmodified production sources.**

- During a gated pre-commit hook, simulate a leftover `refs/heads/dev.lock` and cancel. The result was `Cancelled { cleaned: true }` with no block, while the lock remained.
- Seed an older running commit, a newer queued operation that was cancelled cleanly, and an actual `index.lock`. Restart. Recovery interrupted the older operation and created no lock block.

A clean HEAD and index do not establish absence of lock files. Recovery considers only the newest operation by start time. In addition, `settle` logs lock-discovery and block-storage failures and can clear the worktree intent anyway. Several filesystem errors in `find` are treated as absence.

**Contract.** S13 requires independent durable blocks for lock files left by interrupted writes. §8 requires recovery of operations, worktree intents and lock files.

**Fix.** Inspect locks independently of the `cleaned` flag. Preserve all relevant interrupted operations until their lock scans are complete. Retain durable recovery evidence when inspection or block storage fails.

### 11. Medium — A branch lookup failure is reported as successful removal

`crates/atrium-daemon/src/worktrees.rs:347-357`
`crates/atrium-daemon/src/worktrees/remove.rs:174-177,349-365`
`crates/atrium-daemon/src/worktrees/create.rs:434-442`

**Reproduced.** A Git stand-in returned exit 128 and `fatal: Input/output error` for resolution of the owned branch. `RemoveWorktree(Force)` reported success and forgot the worktree. The branch remained.

`tip` converts every `GitError::Failed` into `None`. Creation cleanup can likewise forget a branch whose absence was never proved.

**Contract.** S7 binds deletion to the recorded tip. The brief requires an honest outcome through failure and recovery.

**Fix.** Distinguish a proven absent ref from an error inspecting it. Propagate ambiguous failures and retain evidence for recovery. Use an existence check with explicit exit-status semantics.

### 12. Medium — Merge preview records a process against the wrong worktree

`crates/atrium-daemon/src/git_ops.rs:721-750`
`crates/atrium-daemon/src/blocks.rs:347-355`
`crates/atrium-daemon/src/worktrees.rs:539-541`

**Reproduced.** Pause `git status` during `PrepareMerge` from a linked worktree and inspect the live store. Its process row named the linked worktree ID and the main checkout's filesystem path.

If cleanup becomes unverified, retirement blocks the root and source worktree. Acknowledging the root leaves the actual checkout without its required independent worktree block. `SetWorktreeBase` similarly reuses the linked checkout's context while resolving in main.

**Contract.** S13 requires an unverified Git process to block its root and its worktree, if any. S6 identifies main as the merge checkout.

**Fix.** Construct the process context from the checkout where each subprocess actually runs. Test the resulting retirement blocks as well as the live identity.

### 13. High — Filesystem waits can outlive deadlines, retain locks and prevent shutdown

`crates/atrium-daemon/src/workspaces/discovery.rs:74-82,347-360`
`crates/atrium-daemon/src/workspaces/registration.rs:101-122`
`crates/atrium-daemon/src/worktrees/locks.rs:176-212`
`crates/atrium-daemon/src/worktrees/create.rs:347,421,469-475`
`crates/atrium-git/src/repository.rs:63-69,201,269-287`

**Reproduced with an instrumented filesystem stall.** Pause discovery at `common_dir` canonicalization. The first registration returned `DeadlineExceeded`. An independent registration was still blocked two seconds later, until I released the first disk lookup.

The blocking-pool probe is awaited without an interruptible boundary. Startup recovery awaits the same work before serving or handling shutdown. Stage B also invokes Git methods with synchronous metadata and canonicalization operations on runtime threads. `locks::recover` holds Edit across `find().await`. The daemon has two runtime workers.

**Contract.** S14 bounds commands. The brief requires bounded shutdown and the handoff explicitly promises disk looks outside Edit and off runtime workers.

**Fix.** Isolate filesystem inspection behind bounded, cancellable waits that release command permits and registration locks. Preserve ownership of actual subprocess cleanup separately. Snapshot recovery inputs under Edit, release it for disk inspection and reacquire it for recording.

### 14. Medium — `run_to_end` can abandon an M1 export

`crates/atrium-daemon/src/main.rs:68`
`crates/atrium-daemon/src/lib.rs:1364-1372`
`crates/atrium-daemon/src/server.rs:345-361`
`crates/atrium-daemon/src/commands.rs:1008-1034,1064-1066`

**Reproduced with a scheduling gate.** Start a real socket `ExportThread`, pause the blocking writer immediately after it creates its output file and stop the daemon. `run_to_end` returned with a zero-byte destination and the writer still unfinished. I released the writer afterward inside the test to ensure cleanup.

The two-second runtime shutdown applies to every blocking task, including detached mutating work. The old runtime drop waited for these workers. Service installation and removal at `commands.rs:863,929` deserve the same audit.

**Contract.** M1 §13 requires a complete export with explicit treatment of damaged messages. The existing daemon export implementation also promises removal of failed output.

**Fix.** Track mutating blocking jobs through shutdown independently of disposable reads. Write exports privately and publish the destination only on successful completion, with a bounded and recoverable cancellation path.

### 15. Medium — Semantic limits still count raw bytes

`crates/atrium-daemon/src/git_ops.rs:260-265,590-595,986-990`
`crates/atrium-daemon/src/git_ops/outcome.rs:17-22`
`crates/atrium-daemon/src/workspaces/registration.rs:5-8`
`crates/atrium-daemon/src/workspaces/discovery.rs:225-230`

**Reproduced with unmodified production sources.** A commit message containing 32,769 backslashes serializes to 65,540 bytes. The 65,536-byte limit should reject it. The daemon accepted and committed it.

The same raw-length pattern appears in PR fields, refs, paths and conflict-path filtering. The display-cut fix does not cover semantic values.

**Contract.** S14 explicitly counts serialized bytes, refuses oversized semantic inputs with `Invalid` and omits oversized output items with a count.

**Fix.** Share a serialized-size predicate across semantic admission and output filtering. Preserve the separately specified character and exact-file-byte rules. Test exact boundaries with quotes, backslashes and control characters.

### 16. Medium — The birth window can reject a legitimate slow creation

`crates/atrium-daemon/src/worktrees.rs:268-288,301-343`
`crates/atrium-daemon/src/worktrees/create.rs:211-238,251-260,296-347`

**Read only.** The record is timestamped before its initial store write. Waiting for the root then gets a fresh five minutes, and creation gets another fresh context. A nearly five-minute root wait followed by a slow checkout inspection can put birth beyond the assumed 308 seconds. Creation can finish successfully, yet later removal calls the original folder replaced.

The error advises moving or deleting the folder and pruning Git. That is poor advice when only the timestamp heuristic failed.

**Contract.** S7 requires an owned worktree to be identified by its recorded identity. The brief requires honest failure descriptions.

**Fix.** Record actual creation evidence at the creation boundary. Distinguish unavailable or inconclusive evidence from proven replacement. Avoid destructive recovery advice based on approximate wall-clock comparisons.

## Bugs already on `dev`

I compared the underlying code against local `dev` at `a81aa87a`. These issues require fixes outside the daemon worker's owned paths.

| Severity | Location | Evidence and fix |
|---|---|---|
| **Critical** | `crates/atrium-git/src/lib.rs:258-268,290-309` | **Reproduced.** Switch away from the owned branch and make its ref symbolic to `refs/heads/dev`. Forced removal deleted the checked-out main branch. `update-ref -d` dereferences the ref. S7 forbids deleting another branch. Reject symbolic targets and use a non-dereferencing, expected-value-protected deletion. This also affects automatic creation rollback. |
| **Critical** | `crates/atrium-git/src/push.rs:229-240` | **Reproduced with unmodified production sources.** Make `refs/remotes/origin/dev` symbolic to a local branch containing unique work. Push `dev`. The upstream installation overwrote that local branch and returned `Pushed { upstream_set: true }`. S4 bounds upstream effects to the named tracking ref. Reject symbolic destinations and update without dereferencing. |
| **High** | `crates/atrium-git/src/runner.rs:254-278,454-479` | The private cancellation token and detached intent cleanup contribute to finding 9. The post-shutdown spawn was reproduced. The detached clear can also leave an unconfirmed row if shutdown wins. Coordinate cancellation with final spawn and track pending intent disposition. |
| **Medium** | `crates/atrium-core/src/lib.rs` — `LeafId` and worktree records | Device and inode alone cannot establish lifetime or registration continuity. The daemon's approximation leaves findings 1–3 open. A contract change is warranted. |
| **Medium** | `crates/atrium-git/src/repository.rs:71-81`, `crates/atrium-git/src/lib.rs:299-311` | `optional` accepts arbitrary Git failures as absence, including branch-deletion verification. Use explicit absence semantics. |
| **Medium** | `crates/atrium-git/src/push.rs:154-162`, `crates/atrium-git/src/lib.rs:479`, `crates/atrium-git/src/changes.rs:514` | The earlier review's over-cap destination ref, commit-info branch and upstream-name concerns remain. Enforce S14 at construction and at the daemon boundary. |
| **Low** | `app/src/ui/ConnectionBanner.tsx:29-33` | The existing restart text describes resumable turns. The new daemon count also includes Git operations, which have different interruption semantics. |

The two symbolic-ref cases are particularly important. They can change or remove a branch the user never selected, even when the daemon's expected-tip check succeeds.

## Answers to points 2–9

### 2. Nothing without the user

Preview consumption and the expected-HEAD check are substantially sound. The root write lock covers the normal Git execution and revalidation paths. I found no automatic push or merge trigger.

The guarantee still fails through replacement identity, branch ownership, self-comparison, late admission and symbolic refs. Findings 1–7 and the first two `dev` bugs are release blockers.

### 3. Folders and branches

An ordinary branch switch within the original checkout is intentionally tolerated. That is useful. It also makes registration identity essential.

A moved or restored checkout with changed device, inode, registration birth or filesystem clock can be refused. A replacement with convincing metadata can be accepted. The handoff underestimates both directions.

The portability concerns are real:

- Btrfs exposes a subvolume's anonymous device number through `stat` and allocates it dynamically, so treating it as a permanent identity across mounts is unsafe. See the [Linux inode implementation](https://raw.githubusercontent.com/torvalds/linux/master/fs/btrfs/inode.c) and [root initialization](https://raw.githubusercontent.com/torvalds/linux/master/fs/btrfs/disk-io.c).
- [OverlayFS documents](https://docs.kernel.org/6.16/filesystems/overlayfs.html) configurations with nonpersistent inode numbers.
- Missing birth times, server clock skew and restored metadata can invalidate the heuristic on network filesystems. The macOS behavior needs actual coverage.

I did not run those filesystem or macOS configurations.

### 4. Honest outcomes and blocks

The normal `Running → Finished` path stores before publishing. Merge-residue storage precedes completion and deduplicates by operation ID. Acknowledgement does not clear `LockFile`, and refresh clears one only on `NotFound`.

The missing lock cases, swallowed lookup failures, incorrect process attribution and late operations prevent an overall pass. I found no ordinary double-finish path. Recovery correctly treats interrupted remote outcomes as uncertain.

### 5. Shutdown

**Sixty seconds is a workspace wait budget, not a daemon exit guarantee.**

- `stop_within` can spend another second acquiring Edit. Connection shutdown, state release and runtime shutdown add their own waits.
- `patient_edit` can consume three eight-second waits. Lock discovery, process cleanup and store writes have further costs. `blocks.rs:284-293` waits for store clearing without a local bound.
- SIGTERM enters Draining. `server.rs:66-70` waits for running work before entering Stopping. There is no overall drain limit. The startup discovery wait can also precede signal handling indefinitely.
- The app's 45-second shutdown command deadline is principally an acknowledgement deadline. The server queues the answer before requesting stop. The upgrade path at `app/src-tauri/src/upgrade.rs:419-429,529-550` continues polling after its 45-second foreground wait.
- The generated service definitions at `crates/atrium-host/src/lifecycle.rs:1299-1356` set no independent stop timeout. The documented [systemd default](https://www.freedesktop.org/software/systemd/man/259/systemd-system.conf.html) is 90 seconds, so an extended drain can exhaust it. Apple's published [launchd manual](https://github.com/apple-oss-distributions/launchd/blob/main/man/launchd.plist.5) gives a 20-second default before SIGKILL. I did not verify a current macOS host.

Concurrent owner shutdown is an improvement. Findings 9, 13 and 14 establish remaining problems. I would define an end-to-end shutdown budget, explicitly budget the graceful drain and coordinate it with service-manager behavior.

### 6. Deadlines, locks and disk looks

I found no conventional lock-order cycle. The main root-write → Edit → hub ordering is coherent, and I found no await while holding the hub's synchronous mutex in the reviewed paths.

There are still awaits under Edit for filesystem recovery, potentially indefinite blocking-pool joins and synchronous filesystem calls on runtime workers. `workspaces.rs:273-275` also opens `/dev/urandom` for some IDs while Edit is held. The submitted store-write exception needs an explicit admission boundary.

### 7. S9 and S14

I found no new automatic status, diff, fingerprint or content-reading operation in A/B recovery. The strengthened reference-transaction test genuinely detects hook-enabled recovery.

The credential and semantic-size defects are reproduced in findings 8 and 15. Failure-to-absence conversions remain particularly concerning for destructive operations.

### 8. Tests

Good improvements include real recovery deletions under marker hooks, the local SSH stand-in, process-row admission, S18 file assertions and meaningful negative mutations.

Remaining weaknesses:

- The registration deadline reset and four disconnected cleanup tokens survived every focused test.
- `git_ops/tests.rs:67-70` uses 100 scheduler yields to infer that a wait has begun. `workspaces/tests.rs:430-440` similarly uses blocking-pool rounds. Neither establishes the intended state.
- `m2s1_git.rs:293-325` explicitly permits the preview to expire before joining the queue. It compares wall-clock expiry with a monotonic implementation.
- `workspaces/tests.rs:25-62` gives child tests a private HOME but leaves system Git configuration enabled. `workspaces.rs:210-214` also conditionally omits the system/global overrides when the process HOME matches the daemon HOME.
- The isolated test helpers accept a successful `--exact` invocation even when it selected zero tests.
- The other-owner socket case remains missing. The S14 clean-filter deadline test exercises cancellation, without exercising the specified large-repository workload.

### 9. Scope and handoffs

The rework changes no contract, schema, dependency or other crate. Beyond the known `main.rs` change, the branch includes `tests/m2s1_git_support/mod.rs`, additional `lib.rs` options and shutdown/counting behavior, and the `ShutdownDaemon` message in `commands.rs`. These exceed the literal narrow ownership list and should be explicitly accepted by the orchestrator. The separate handoff and review files are also outside the worker's listed handoff path.

The handoffs are useful but overstate completion. The claims about all ten closures, ownership after replacement, maximum creation delay, immediate cancellation, absolute deadline coverage and disk inspection need revision. Both still describe the rework as uncommitted. The reported 319 runnable and 38 ignored tests match the current test inventory.

The stated limitation about remotes containing `/` is unreachable through the current S4 remote-name validation at `crates/atrium-git/src/push.rs:45-52`.

## What I ran

In the requested worktree, with Rust 1.99.1 and Git 2.56.1:

- `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=6 cargo clippy --locked --offline -p atrium-daemon --all-targets -- -D warnings` — **passed**.
- `CARGO_TARGET_DIR=target CARGO_BUILD_JOBS=6 cargo test --locked --offline -p atrium-daemon --no-fail-fast --quiet` — **failed**, with 19 failures across the library, `m2s1_recovery` and `m2s1_worktrees`. The sandbox exposes `/` and `/home` as owned by UID 65534, triggering the S7 ancestor check. Automatic approval rejected the unsandboxed rerun without supplying a further reason.
- Cargo test inventories — 357 tests, 38 ignored.
- `git diff --check f336ab3c..HEAD` — passed.

In a disposable `/tmp` archive of HEAD:

- Adjusted the ancestor-walk fixture to start at the private, user-owned `0700` archive directory for paths inside it. The library and four focused integration targets then passed **167 tests, zero failures, two ignored**.
- Ran additional socket reproducers for replacement directories, branch ownership, conditional deletion, repository replacement, checkout replacement, deadlines, preview expiry, credentials, lock recovery, process attribution, ref lookup errors and symbolic refs.
- Reran seven reproducers with all production sources restored. All seven still demonstrated their respective failures.
- Ran instrumented scheduling tests for shutdown, discovery and M1 export, including the full 60-second workspace shutdown.
- Ran the targeted regression mutations described above.

I deleted the disposable copy and verified that the requested worktree is clean. I started no standalone daemon, made no commits, pushed nothing and posted no external comments.

## What I only read

The requested brief, handoffs, reviews and contract sections, the complete `f336ab3c..HEAD` diff, stage B and its foundation dependencies, and relevant Git, store, host, app and upgrade implementations. I also checked the published service-manager and filesystem documentation cited above.

I did not run macOS, Git 2.39, a real service-manager shutdown, a real network filesystem stall, or every possible safety mutation. Stage C, its remaining ignored tests and M2S1-07b are excluded from this verdict.