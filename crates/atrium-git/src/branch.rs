//! The branches that Atrium makes and deletes (S7). The mark that says so is a
//! setting of the branch, `branch.<name>.atrium-id`, in the repository's own
//! configuration file and no other. Git moves and removes it with the branch,
//! except in `update-ref`, so here the mark goes first.

use crate::{
    BranchDelete, Git, GitCtx, GitError, Repo, WorktreeEntry,
    commit::cleaned,
    marks::check_mark,
    outcome::End,
    repository::{reason, semantic, shown},
    runner::args,
    worktree::refuse,
};

/// How a write of `git config` or of a question about it begins. Without
/// `--local`, git would also look at the user's own and at a worktree's file.
const OWN_CONFIG: [&str; 3] = ["config", "--local", "--no-includes"];

fn reference(branch: &str) -> String {
    format!("refs/heads/{branch}")
}
fn mark_key(branch: &str) -> String {
    format!("branch.{branch}.atrium-id")
}
/// An error after a change that was not undone. `what` is what is left.
fn left(error: GitError, what: &str) -> GitError {
    match error {
        GitError::Cancelled { .. } | GitError::Timeout { .. } | GitError::Failed { .. } => {
            cleaned(error, false)
        }
        error => GitError::Unknown(format!("{what}: {}", reason(&error))),
    }
}

impl Git {
    /// Every mark that the branch has. One that counts is there exactly once.
    async fn branch_marks(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
    ) -> Result<Vec<Vec<u8>>, GitError> {
        let key = mark_key(branch);
        let argv = [&OWN_CONFIG[1..], &["--null", "--get-all", &key]].concat();
        let marks = self.config_list(ctx, &repo.main, &argv).await?;
        let mut marks: Vec<_> = marks.split(|b| *b == 0).map(<[u8]>::to_vec).collect();
        marks.pop();
        Ok(marks)
    }
    /// Whether a ref has this name, a broken or symbolic one included. An error
    /// if that can't be told.
    async fn branch_exists(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        reference: &str,
    ) -> Result<bool, GitError> {
        self.refuse_symbolic(ctx, &repo.main, reference).await?;
        // Unlike `rev-parse`, it takes no other ref for one of this name.
        let argv = ["show-ref", "--verify", "--hash", reference];
        match self.text(ctx, &repo.main, &argv).await {
            Ok(_) => return Ok(true),
            Err(GitError::Failed { .. }) => (),
            Err(e) => return Err(e),
        }
        // Its failure is no proof.
        match self.prove_absent(ctx, &repo.main, reference).await {
            Ok(()) => Ok(false),
            Err(error @ (GitError::Failed { .. } | GitError::Precondition(_))) => {
                Err(refuse(&format!(
                    "can't tell whether {} exists; nothing was changed. Check the repository \
                     with `git fsck` and try again: {}",
                    shown(reference.as_bytes()),
                    reason(&error)
                )))
            }
            Err(e) => Err(e),
        }
    }
    /// Of a branch that exists and isn't symbolic.
    async fn require_mark(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        mark: &str,
    ) -> Result<(), GitError> {
        let name = shown(branch.as_bytes());
        let marks = match self.branch_marks(ctx, repo, branch).await {
            Err(error @ GitError::Failed { .. }) => {
                return Err(refuse(&format!(
                    "can't tell whether Atrium made the branch {name}, so it was left alone: {}",
                    reason(&error)
                )));
            }
            marks => marks?,
        };
        let why = match &*marks {
            [found] if found == mark.as_bytes() => return Ok(()),
            [] => "it has no mark",
            [_] => "it has another mark",
            _ => "it has more than one mark",
        };
        Err(refuse(&format!(
            "the branch {name} isn't the one that Atrium made, so it was left alone: {why}"
        )))
    }

    pub(crate) async fn verify_branch_impl(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        mark: &str,
    ) -> Result<(), GitError> {
        check_mark(mark)?;
        self.check_branch(ctx, &repo.main, branch).await?;
        if !self.branch_exists(ctx, repo, &reference(branch)).await? {
            return Err(refuse(&format!(
                "there is no branch {}",
                shown(branch.as_bytes())
            )));
        }
        self.require_mark(ctx, repo, branch, mark).await
    }

    pub(crate) async fn create_branch_impl(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        at: &str,
        mark: &str,
    ) -> Result<(), GitError> {
        check_mark(mark)?;
        // Git leaves the settings of such a branch behind when it deletes it.
        if branch.contains(']') {
            return Err(GitError::Invalid("a branch can't have `]` in it".into()));
        }
        let reference = reference(branch);
        let checks = async {
            self.check_branch(ctx, &repo.main, branch).await?;
            let commit = self.resolve(ctx, repo, at).await?;
            self.refuse_symbolic(ctx, &repo.main, &reference).await?;
            let argv = ["rev-parse", "--verify", "--end-of-options", &reference];
            if self.optional(ctx, &repo.main, &argv).await?.is_some() {
                return Err(refuse("branch already exists"));
            }
            Ok(commit)
        };
        let commit = checks.await.map_err(|e| cleaned(e, true))?;
        // `git branch` would create the branch that a dangling symbolic ref
        // points to. The empty old value: the ref must not exist. (Git 2.39
        // replaces a dangling one that appeared since the check, and only it.)
        let message = format!("branch: Created from {commit}");
        let argv = args(&[
            "update-ref",
            "--no-deref",
            "-m",
            &message,
            &reference,
            &commit,
            "",
        ]);
        let (ending, result) = self
            .run_write(ctx, &repo.main, &argv, false, Default::default())
            .await?;
        let (git, cleanup) = self.cleaning(ctx);
        let name = shown(reference.as_bytes());
        if !matches!(ending, End::Zero) {
            // A branch that is there now may be somebody else's: it stays.
            let error = result
                .err()
                .unwrap_or_else(|| GitError::Unknown("its creation was interrupted".into()));
            let absent = git.prove_absent(&cleanup, &repo.main, &reference).await;
            if absent.is_ok() {
                return Err(cleaned(error, true));
            }
            return Err(left(error, &format!("{name} may have been made")));
        }
        // From here on the branch is this call's.
        let marked = match git.branch_tip(&cleanup, &repo.main, branch).await {
            Ok(tip) if tip == commit => self.mark_branch(ctx, repo, branch, mark).await,
            Ok(_) => Err(GitError::Unknown("created branch not verified".into())),
            Err(e) => Err(e),
        };
        let Err(error) = marked else {
            return Ok(());
        };
        match git
            .take_back(&cleanup, repo, branch, &reference, &commit, mark)
            .await
        {
            Ok(()) => Err(cleaned(error, true)),
            Err(why) => Err(left(
                error,
                &format!(
                    "{name} was made, but couldn't be marked as Atrium's nor taken back ({}); \
                     it is yours to keep or delete",
                    crate::changes::cut(&reason(&why), 512)
                ),
            )),
        }
    }
    /// In place of any mark that the name still had.
    async fn mark_branch(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        mark: &str,
    ) -> Result<(), GitError> {
        let key = mark_key(branch);
        let argv = args(&[&OWN_CONFIG[..], &["--replace-all", &key, mark]].concat());
        let (_, result) = self
            .run_write(ctx, &repo.main, &argv, false, Default::default())
            .await?;
        // However git ended: nobody else writes this id.
        let (git, cleanup) = self.cleaning(ctx);
        match git.branch_marks(&cleanup, repo, branch).await {
            Ok(marks) if marks == [mark.as_bytes()] => Ok(()),
            marks => {
                result?;
                marks?;
                Err(GitError::Unknown("the branch's mark isn't there".into()))
            }
        }
    }
    /// Removes this mark from the branch, wherever it is in the list.
    fn unmark(branch: &str, mark: &str) -> Vec<std::ffi::OsString> {
        let key = mark_key(branch);
        args(
            &[
                &OWN_CONFIG[..],
                &["--fixed-value", "--unset-all", &key, mark],
            ]
            .concat(),
        )
    }
    /// Deletes the branch that this call has just made, and what it may have
    /// written of the mark: no mark outlives its branch.
    async fn take_back(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        reference: &str,
        commit: &str,
        mark: &str,
    ) -> Result<(), GitError> {
        let marks = self.branch_marks(ctx, repo, branch).await?;
        if marks.iter().any(|found| found == mark.as_bytes()) {
            let argv = Self::unmark(branch, mark);
            self.run(ctx, &repo.main, &argv, false, None, &[]).await?;
        }
        let argv = ["update-ref", "--no-deref", "-d", reference, commit];
        self.text(ctx, &repo.main, &argv).await?;
        self.prove_absent(ctx, &repo.main, reference).await
    }

    pub(crate) async fn delete_branch_impl(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        branch: &str,
        expected_tip: Option<&str>,
        if_merged: bool,
        mark: &str,
    ) -> Result<BranchDelete, GitError> {
        check_mark(mark)?;
        expected_tip.map_or(Ok(()), semantic)?;
        let reference = reference(branch);
        // Nothing is written here, so every answer is `cleaned`.
        let checks = async {
            self.check_branch(ctx, &repo.main, branch).await?;
            if !self.branch_exists(ctx, repo, &reference).await? {
                return Ok(Err(BranchDelete::Missing));
            }
            self.require_mark(ctx, repo, branch, mark).await?;
            let worktrees = self.worktrees(ctx, repo).await?;
            if worktrees
                .iter()
                .any(|w| w.branch.as_deref() == Some(branch))
            {
                return Err(refuse("branch is checked out"));
            }
            let Some(expected) = expected_tip else {
                return Err(refuse(&format!(
                    "the commit of {} wasn't known before the removal, so it was left alone",
                    shown(reference.as_bytes())
                )));
            };
            if self.branch_tip(ctx, &repo.main, branch).await? != expected {
                return Err(GitError::Changed("branch"));
            }
            if if_merged {
                let merged = self.is_merged(ctx, repo, &worktrees, branch, expected);
                if !merged.await? {
                    return Ok(Err(BranchDelete::NotMerged));
                }
            }
            Ok(Ok(expected))
        };
        let expected = match checks.await.map_err(|e| cleaned(e, true))? {
            Ok(expected) => expected,
            Err(answer) => return Ok(answer),
        };

        let (ending, result) = self
            .run_write(
                ctx,
                &repo.main,
                &Self::unmark(branch, mark),
                false,
                Default::default(),
            )
            .await?;
        let (git, cleanup) = self.cleaning(ctx);
        let name = shown(reference.as_bytes());
        if !matches!(ending, End::Zero) {
            let error = result
                .err()
                .unwrap_or_else(|| GitError::Unknown("git was interrupted".into()));
            return Err(
                if git.require_mark(&cleanup, repo, branch, mark).await.is_ok() {
                    cleaned(error, true)
                } else {
                    left(
                        error,
                        &format!("{name} stays, but may have lost Atrium's mark"),
                    )
                },
            );
        }
        // If the ref turned symbolic since the check, only that ref goes. From
        // here on nothing gives the mark back: a branch that stays is the user's.
        let lost = format!(
            "{name} has lost Atrium's mark and wasn't shown to be deleted; if it is still there, \
             it is yours to keep or delete"
        );
        let argv = args(&["update-ref", "--no-deref", "-d", &reference, expected]);
        let (ending, result) = self
            .run_write(ctx, &repo.main, &argv, false, Default::default())
            .await
            .map_err(|error| left(error, &lost))?;
        if !matches!(ending, End::Zero) {
            let error = result
                .err()
                .unwrap_or_else(|| GitError::Unknown("git was interrupted".into()));
            return Err(left(error, &lost));
        }
        // Its time runs from here.
        let (git, cleanup) = self.cleaning(ctx);
        match git.prove_absent(&cleanup, &repo.main, &reference).await {
            Ok(()) => Ok(BranchDelete::Deleted),
            Err(refused @ GitError::Cancelled { .. }) => Err(cleaned(refused, false)),
            Err(e) => Err(GitError::Unknown(format!(
                "git deleted {name}, but couldn't confirm that it is gone; check it with \
                 `git show-ref`: {}",
                reason(&e)
            ))),
        }
    }
    /// Whether the branch at `tip` is merged into the one that the main checkout
    /// has now, as git names it: not if that is none, unborn or the same one.
    async fn is_merged(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
        worktrees: &[WorktreeEntry],
        branch: &str,
        tip: &str,
    ) -> Result<bool, GitError> {
        // Git lists the main checkout first.
        let Some(WorktreeEntry {
            branch: Some(into),
            head: Some(head),
            bare: false,
            ..
        }) = worktrees.first()
        else {
            return Ok(false);
        };
        if into == branch {
            return Ok(false);
        }
        let argv = [
            "branch",
            "--format=%(refname) %(objectname)",
            "--merged",
            head,
            "--list",
            branch,
        ];
        let merged = self.text(ctx, &repo.main, &argv).await?;
        let wanted = format!("{} {tip}", reference(branch));
        Ok(merged.lines().any(|line| line == wanted))
    }
}
