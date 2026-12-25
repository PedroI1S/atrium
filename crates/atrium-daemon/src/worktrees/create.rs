//! Creating an owned worktree (S7). Each step is stored before the next one,
//! so a crash leaves a record that says exactly what Atrium made:
//! 1. the intent, which the client gets as `Creating`;
//! 2. the empty leaf, then its `LeafId`;
//! 3. the branch, then `branch_created`;
//! 4. the checkout, then `Ready`.

use super::*;
use crate::commands::Decision;
use crate::git_ops::{Tracked, track};
use atrium_checks::AtriumToml;
use atrium_git::Git;

const DEFAULT_PREFIX: &str = "atrium/";
const BRANCHES: &str = "refs/heads/";

/// The folder and branch name of a worktree. Never cut: a name that gives
/// too long a slug is refused.
fn slug(name: &str) -> Result<String, Failure> {
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(invalid("Invalid worktree name"));
    }
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() || slug.len() > WORKTREE_SLUG_MAX {
        return Err(invalid(
            "The worktree name must give 1 to 40 letters, digits and dashes",
        ));
    }
    Ok(slug.to_owned())
}

struct Settings {
    dir: Option<String>,
    prefix: String,
    base: Option<String>,
}

/// `[worktree]` decides where files are written, so like the checks it is
/// used only from a file that the user trusts. A file that changes nothing
/// here needs no trust.
fn settings(loaded: config::Loaded, own_base: bool) -> Result<Settings, Failure> {
    let trusted = match loaded.file.state {
        ConfigState::Missing => {
            return Ok(Settings {
                dir: None,
                prefix: DEFAULT_PREFIX.into(),
                base: None,
            });
        }
        ConfigState::Present { trusted, .. } => trusted,
        ConfigState::TooLarge { .. } => false,
    };
    let Some(AtriumToml { worktree, .. }) = loaded.parsed else {
        return Err(failure(ErrorCode::Precondition, "atrium.toml has errors"));
    };
    let base = worktree.base.filter(|_| !own_base);
    let plain = worktree.dir.is_none() && worktree.branch_prefix == DEFAULT_PREFIX;
    if !trusted && !(plain && base.is_none()) {
        return Err(failure(
            ErrorCode::Untrusted,
            "atrium.toml says where worktrees go: trust it first",
        ));
    }
    Ok(Settings {
        dir: worktree.dir,
        prefix: worktree.branch_prefix,
        base,
    })
}

fn folder(inner: &Inner, root: &RootRecord, dir: Option<&str>, slug: &str) -> PathBuf {
    let dir = match dir {
        Some(dir) => match dir.strip_prefix("~/") {
            Some(rest) => inner.home.join(rest),
            None => dir.into(),
        },
        None => {
            let mut name = root.path.file_name().unwrap_or_default().to_owned();
            name.push("-wt");
            root.path.with_file_name(name)
        }
    };
    // Spelled as git reports it: no doubled or trailing slashes.
    dir.join(slug).components().collect()
}

/// Before anything is stored, and without the disk, so it can run under Edit.
/// `create_leaf` walks the ancestors, checks who owns them and refuses a
/// folder that exists.
fn check_folder(inner: &Inner, path: &Path) -> Result<(), Failure> {
    let refuse = |why: &str| Err(failure(ErrorCode::Precondition, why));
    if path.to_str().is_none_or(|p| !fits(p, MAX_PATH_BYTES)) {
        return Err(invalid("The worktree's path is too long"));
    }
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return refuse("The worktree folder must be absolute, without ..");
    }
    if path.starts_with(&inner.ws.slots_root)
        || inner
            .protected_paths
            .iter()
            .chain(&inner.data_paths)
            .chain(&inner.protected_prefixes)
            .any(|p| path.starts_with(p))
    {
        return refuse("The worktree folder is inside a protected folder");
    }
    let hub = inner.hub();
    let mut taken = hub.ws.trees.values().map(|t| &t.path).chain(
        hub.ws
            .spaces
            .values()
            .flat_map(|w| &w.roots)
            .map(|r| &r.path),
    );
    if taken.any(|t| path.starts_with(t)) {
        return refuse("The worktree folder is taken, or inside a registered checkout");
    }
    Ok(())
}

/// Only in memory until the command (possibly StartThread) is accepted.
pub(crate) struct Creation {
    pub(crate) workspace: WorkspaceId,
    pub(crate) t: WorktreeRecord,
    root: RootRecord,
}

impl Creation {
    pub(crate) async fn admit(
        &mut self,
        inner: &Arc<Inner>,
        edit: &Edit<'_>,
        decision: &Decision,
        session: bool,
    ) -> Result<Tracked, Failure> {
        let summary = edit.summary(&self.workspace)?;
        let t = &mut self.t;
        if !summary.roots.iter().any(|r| r.root_id == t.root_id) {
            return Err(unknown());
        }
        if inner.hub().ws.trees.len() >= MAX_WORKTREES_TOTAL {
            return Err(failure(ErrorCode::LimitReached, "Worktree limit reached"));
        }
        blocks::check(inner, Action::Write(&t.root_id, None))?;
        check_folder(inner, &t.path)?;
        let tracked = track(inner, &t.worktree_id.0)?;
        t.created_ms = now_ms();
        t.updated_ms = t.created_ms;
        if session {
            decision.act(inner)?;
        } else {
            decision.accept(inner, json!(tree_summary(&self.workspace, t, None)))?;
        }
        if let Err(error) = edit.store().put_worktree(t).await {
            let error = store_failure(error);
            if decision.needs_outcome(&error) {
                report_failure(edit, &self.workspace, t, &error).await;
            }
            return Err(error);
        }
        Ok(tracked)
    }

    // For a session, publish only once its title is durable too.
    pub(crate) fn start(
        self,
        inner: &Arc<Inner>,
        edit: &Edit<'_>,
        tracked: Tracked,
    ) -> WorktreeSummary {
        let worktree = tree_summary(&self.workspace, &self.t, None);
        edit.post(ServerMessage::WorktreeUpdated {
            worktree: worktree.clone(),
        });
        tokio::spawn(run(inner.clone(), self, tracked));
        worktree
    }
}

pub(super) async fn create(
    inner: &Arc<Inner>,
    workspace: WorkspaceId,
    root_id: RootId,
    name: String,
    base: Option<String>,
    decision: &Decision,
) -> Result<Value, Failure> {
    let mut creation = plan(inner, workspace, root_id, name, base, decision.until).await?;
    let edit = inner.ws.edit_until(inner, decision.until).await?;
    let tracked = creation.admit(inner, &edit, decision, false).await?;
    Ok(json!(creation.start(inner, &edit, tracked)))
}

pub(crate) async fn plan(
    inner: &Arc<Inner>,
    workspace: WorkspaceId,
    root_id: RootId,
    name: String,
    base: Option<String>,
    until: Instant,
) -> Result<Creation, Failure> {
    let slug = slug(&name)?;
    if let Some(base) = &base {
        check_ref(base)?;
    }
    let (edit, loaded) = config::current(inner, &workspace, &root_id, until).await?;
    blocks::check(inner, Action::Write(&root_id, None))?;
    let root = root_record(edit.store(), &root_id).await?;
    drop(edit);
    let settings = settings(loaded, base.is_some())?;
    let path = folder(inner, &root, settings.dir.as_deref(), &slug);
    check_folder(inner, &path)?;
    let branch = format!("{}{slug}", settings.prefix);
    // Git is given the branch with its full name too, within the same cap.
    check_ref(&branch)?;
    check_ref(&format!("{BRANCHES}{branch}"))?;

    let ctx = in_main(inner, &root, until);
    let target = path.clone();
    let free = look(&ctx, move || {
        std::fs::symlink_metadata(&target).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
    });
    if !free.await.map_err(|e| git_failure(inner, e))? {
        return Err(failure(
            ErrorCode::Precondition,
            "The worktree folder exists already",
        ));
    }
    let git = git_read(inner);
    let (name, revision) = match base.or(settings.base) {
        Some(name) => (name.clone(), name),
        None => {
            let main = entries(&git, &ctx, &root).await;
            let main = main.map_err(|e| git_failure(inner, e))?.swap_remove(0);
            let name = main.branch.ok_or_else(|| {
                failure(
                    ErrorCode::Precondition,
                    "The main checkout is on no branch: choose a base",
                )
            })?;
            let revision = format!("{BRANCHES}{name}");
            (name, revision)
        }
    };
    if !fits(&name, MAX_REF_BYTES) {
        return Err(failure(
            ErrorCode::Precondition,
            "The base name is too long for Atrium",
        ));
    }
    let commit = resolve(inner, &git, &ctx, &root, &revision).await?;
    match tip(&git, &ctx, &root, &branch).await {
        Ok(Some(_)) => {
            return Err(failure(
                ErrorCode::Precondition,
                "The branch exists already",
            ));
        }
        Ok(None) => {}
        Err(error) => return Err(git_failure(inner, error)),
    }

    available(inner, until)?;
    let t = WorktreeRecord {
        worktree_id: WorktreeId(new_id("wt_").map_err(internal)?),
        root_id,
        path,
        kind: WorktreeKind::Owned,
        branch: Some(branch.clone()),
        base: Some(BaseRef {
            name,
            commit: commit.clone(),
        }),
        leaf: None,
        state: WorktreeState::Creating,
        op: Some(WorktreeOp::Create {
            branch,
            branch_created: false,
            base_commit: commit,
        }),
        verdict_seq: 0,
        // Both timestamps are set at admission.
        created_ms: 0,
        updated_ms: 0,
    };
    Ok(Creation { workspace, root, t })
}

async fn run(inner: Arc<Inner>, creation: Creation, tracked: Tracked) {
    let Creation {
        workspace,
        root,
        mut t,
    } = creation;
    let until = Instant::now() + GIT_WORKTREE_TIMEOUT;
    let cancel = &tracked.cancel;
    let guard = tokio::select! {
        biased;
        () = cancel.cancelled() => Err(failure(ErrorCode::Busy, "Daemon stopping")),
        guard = RootWrite::acquire(&inner, &t.root_id, Some(&t.worktree_id), until) => guard,
    };
    let (ended, guard) = match guard {
        Ok(guard) => {
            let ended = make(&inner, &guard, &workspace, &root, &mut t, cancel).await;
            (ended, Some(guard))
        }
        Err((_, message)) => {
            // Nothing was made, so the branch, if there is one, isn't ours.
            t.branch = None;
            (Err(Stop::Failed(message)), None)
        }
    };
    let head = match ended {
        Ok(head) => {
            t.state = WorktreeState::Ready;
            head
        }
        Err(Stop::Failed(message)) => {
            t.state = failed(&message);
            None
        }
        Err(Stop::Leave) => return,
    };
    t.op = None;
    let left = match (&t.state, &guard) {
        (WorktreeState::Failed { .. }, Some(_)) => locks::find(&root, &t.path).await,
        _ => Vec::new(),
    };
    settle(&inner, &workspace, &mut t, &left, cancel, |s| {
        s.head = head.clone()
    })
    .await;
}

pub(super) async fn make(
    inner: &Arc<Inner>,
    guard: &RootWrite,
    workspace: &WorkspaceId,
    root: &RootRecord,
    t: &mut WorktreeRecord,
    cancel: &CancelToken,
) -> Result<Option<String>, Stop> {
    let until = Instant::now() + GIT_WORKTREE_TIMEOUT + COMMAND_DEADLINE;
    let id = t.worktree_id.clone();
    let ctx = context(&t.root_id, Some(&id), &t.path, None, until, cancel);
    let error = match steps(inner, guard.git(), &ctx, workspace, root, t).await {
        Ok(entry) => return Ok(entry.head),
        Err((_, message)) => message,
    };
    // The cleanup doesn't listen to the cancel that may have caused it.
    let ctx = late_context(inner, &t.root_id, &id, &t.path, None);
    let Some(WorktreeOp::Create {
        branch,
        branch_created,
        base_commit,
    }) = t.op.clone()
    else {
        return Err(Stop::Failed(error));
    };
    match undo(
        guard.git(),
        &ctx,
        root,
        t,
        branch,
        branch_created,
        &base_commit,
    )
    .await
    {
        Ok(left) => Err(Stop::Failed(format!("{error}{left}"))),
        // The daemon is going: the next start reads the intent.
        Err(_) if inner.phase() == Phase::Stopping => Err(Stop::Leave),
        Err(undone) => Err(Stop::Failed(format!("{error}. Not cleaned up: {undone}"))),
    }
}

pub(super) async fn steps(
    inner: &Arc<Inner>,
    git: &Arc<Git>,
    ctx: &GitCtx,
    workspace: &WorkspaceId,
    root: &RootRecord,
    t: &mut WorktreeRecord,
) -> Result<WorktreeEntry, Failure> {
    let failed = |e| git_failure(inner, e);
    // Nothing is made once it is cancelled: this look says so too.
    check_checkout(ctx, root, &root.path).await?;
    check_folder_again(inner, t)?;
    // No process: the recorder doesn't ask about this one.
    blocks::check(inner, Action::Write(&t.root_id, Some(&t.worktree_id)))?;
    let (repository, path) = (repo(root), t.path.clone());
    let made = change(git, move |git| git.create_leaf(&repository, &path)).await;
    let (dev, ino) = made.map_err(failed)?;
    t.leaf = Some(LeafId { dev, ino });
    store_step(inner, workspace, t).await?;

    let Some(WorktreeOp::Create {
        branch,
        base_commit,
        ..
    }) = t.op.clone()
    else {
        return Err(internal("a creation without its intent"));
    };
    git.create_branch(ctx, &repo(root), &branch, &base_commit)
        .await
        .map_err(failed)?;
    t.op = Some(WorktreeOp::Create {
        branch: branch.clone(),
        branch_created: true,
        base_commit,
    });
    store_step(inner, workspace, t).await?;

    git.add_worktree(ctx, &repo(root), &t.path, &branch)
        .await
        .map_err(failed)
}

/// Another worktree can have been registered around this folder since.
fn check_folder_again(inner: &Inner, t: &WorktreeRecord) -> Result<(), Failure> {
    let hub = inner.hub();
    let mut others = hub
        .ws
        .trees
        .values()
        .filter(|o| o.worktree_id != t.worktree_id);
    if others.any(|o| t.path.starts_with(&o.path)) {
        return Err(failure(
            ErrorCode::Precondition,
            "The worktree folder is inside a registered checkout",
        ));
    }
    Ok(())
}

async fn store_step(
    inner: &Arc<Inner>,
    workspace: &WorkspaceId,
    t: &mut WorktreeRecord,
) -> Result<(), Failure> {
    let edit = inner.ws.edit(inner).await?;
    t.updated_ms = now_ms();
    save(&edit, workspace, t, |_| {})
        .await
        .map(|_| ())
        .map_err(store_failure)
}

/// Takes back what this creation made, and only that: the leaf if it is
/// still that folder and empty, and the branch if it is still where Atrium
/// put it. Automatic-safe. Says what is left, for the user, and keeps
/// `t.branch` only if the branch is Atrium's and still there.
async fn undo(
    git: &Arc<Git>,
    ctx: &GitCtx,
    root: &RootRecord,
    t: &mut WorktreeRecord,
    branch: String,
    branch_created: bool,
    base_commit: &str,
) -> Result<&'static str, GitError> {
    t.branch = branch_created.then(|| branch.clone());
    let mut left = "";
    if let Some(id) = t.leaf {
        if let Leaf::Ours(_) = look_at_leaf(ctx, t).await? {
            let path = t.path.clone();
            change(git, move |git| {
                git.remove_empty_leaf(&path, (id.dev, id.ino))
            })
            .await?;
        }
        left = match look_at_leaf(ctx, t).await? {
            Leaf::Nothing => "",
            Leaf::Ours(_) => ". Its folder isn't empty and was left in place",
            Leaf::Replaced | Leaf::Unsure(_) => {
                ". The folder there may not be the one that Atrium made, and was left in place"
            }
        };
    }
    if !branch_created {
        return Ok(left);
    }
    // Gone already: the user did it, or a crash came after the deletion.
    // Asked first, because git's failure to delete it looks the same.
    if tip(git, ctx, root, &branch).await?.is_none() {
        t.branch = None;
        return Ok(left);
    }
    match git
        .delete_branch(ctx, &repo(root), &branch, base_commit, None)
        .await
    {
        Ok(()) => t.branch = None,
        // Somebody's commits are on it, or it is checked out.
        Err(GitError::Changed(_) | GitError::Precondition(_)) => {
            if left.is_empty() {
                left = ". Its branch is in use and was kept";
            }
        }
        Err(error) => return Err(error),
    }
    Ok(left)
}

/// After a crash: a checkout that git finished is adopted, anything else is
/// taken back.
pub(super) async fn recover(
    git: &Arc<Git>,
    ctx: &GitCtx,
    root: &RootRecord,
    t: &mut WorktreeRecord,
    branch: String,
    branch_created: bool,
    base_commit: &str,
) -> Result<(), Stop> {
    const INTERRUPTED: &str = "The creation was interrupted by a restart";
    let finished = async {
        let main = check_checkout(ctx, root, &root.path).await;
        main.map_err(|(_, message)| GitError::Precondition(message))?;
        let entries = entries(git, ctx, root).await?;
        let mut entries = entries.into_iter();
        let ours = |e: &WorktreeEntry| e.path == t.path && e.branch.as_ref() == Some(&branch);
        let Some(entry) = entries.find(ours) else {
            return Ok::<_, GitError>(false);
        };
        let (root, t) = (root.clone(), t.clone());
        look(ctx, move || is_complete(&root, &t, &entry)).await
    }
    .await;
    let error = match finished {
        Ok(true) if branch_created => {
            t.branch = Some(branch);
            return Ok(());
        }
        Ok(_) => match undo(git, ctx, root, t, branch, branch_created, base_commit).await {
            Ok(left) => return Err(Stop::Failed(format!("{INTERRUPTED}{left}"))),
            Err(error) => error,
        },
        Err(error) => {
            t.branch = branch_created.then_some(branch);
            error
        }
    };
    Err(Stop::Failed(format!(
        "{INTERRUPTED}. Not cleaned up: {error}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slug_is_plain_and_never_cut() {
        for (name, expected) in [
            ("Fix login", "fix-login"),
            ("  ../..//a b--c! ", "a-b-c"),
            ("Ação 2", "a-o-2"),
        ] {
            assert_eq!(slug(name).unwrap(), expected);
        }
        assert_eq!(slug(&"a".repeat(WORKTREE_SLUG_MAX)).unwrap().len(), 40);
        for bad in [
            "",
            "  ",
            "..",
            "é",
            "a\nb",
            &"a".repeat(WORKTREE_SLUG_MAX + 1),
        ] {
            assert_eq!(slug(bad).unwrap_err().0, ErrorCode::Invalid, "{bad:?}");
        }
    }
}
