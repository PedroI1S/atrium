use crate::{
    Git, GitCtx, GitError, MergeSpec,
    commit::{cleaned, cleanup_ctx},
    runner::args,
};
use atrium_protocol::{git::MergeMode, limits::MAX_BLOCKERS};
use std::path::Path;
impl Git {
    pub(crate) async fn clean_status(&self, ctx: &GitCtx, wt: &Path) -> Result<bool, GitError> {
        let out = self
            .run(
                ctx,
                wt,
                &args(&["status", "--porcelain=v1", "-z", "--untracked-files=all"]),
                false,
                None,
                &[],
            )
            .await?;
        Ok(!out.overflow && out.bytes.is_empty())
    }
    async fn is_ancestor(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        old: &str,
        new: &str,
    ) -> Result<bool, GitError> {
        let argv = ["merge-base", "--is-ancestor", old, new];
        match self.text(ctx, wt, &argv).await {
            Ok(_) => Ok(true),
            Err(GitError::Failed { code: Some(1), .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }
    pub(crate) async fn merge_spec_impl(
        &self,
        ctx: &GitCtx,
        main: &Path,
        branch: &str,
        into: &str,
        mode: MergeMode,
    ) -> Result<MergeSpec, GitError> {
        self.check_branch(ctx, main, branch).await?;
        self.check_branch(ctx, main, into).await?;
        let info = self.discover(ctx, main).await?;
        if !info.is_main {
            return Err(GitError::NotMainWorktree);
        }
        let branch_commit = self
            .resolve_at(ctx, main, &format!("refs/heads/{branch}"))
            .await?;
        let into_commit = self
            .resolve_at(ctx, main, &format!("refs/heads/{into}"))
            .await?;
        let mut blockers = vec![];
        if info.branch.as_deref() != Some(into) || info.head.as_deref() != Some(&into_commit) {
            blockers.push("main checkout is not on the target branch".into());
        }
        if !self.clean_status(ctx, main).await? {
            blockers.push("main checkout has staged, unstaged or untracked changes".into());
        }
        if self.operation(ctx, main).await?.is_some() {
            blockers.push("an operation is in progress".into());
        }
        if self
            .is_ancestor(ctx, main, &branch_commit, &into_commit)
            .await?
        {
            blockers.push("the branch is already merged".into());
        } else if mode == MergeMode::FfOnly
            && !self
                .is_ancestor(ctx, main, &into_commit, &branch_commit)
                .await?
        {
            blockers.push("merge is not a fast-forward".into());
        }
        blockers.truncate(MAX_BLOCKERS);
        Ok(MergeSpec {
            branch: branch.into(),
            branch_commit,
            into: into.into(),
            into_commit,
            mode,
            blockers,
        })
    }
    pub(crate) async fn merge_impl(
        &self,
        ctx: &GitCtx,
        main: &Path,
        spec: &MergeSpec,
    ) -> Result<String, GitError> {
        let current = self
            .merge_spec(ctx, main, &spec.branch, &spec.into, spec.mode)
            .await
            .map_err(|e| cleaned(e, true))?;
        if current != *spec {
            return Err(GitError::Changed("merge"));
        }
        if !current.blockers.is_empty() {
            return Err(GitError::Precondition(current.blockers.join("; ")));
        }
        let argv = match spec.mode {
            MergeMode::FfOnly => args(&["merge", "--ff-only", &spec.branch_commit]),
            MergeMode::NoFf => args(&[
                "merge",
                "--no-ff",
                "-m",
                &format!("Merge branch '{}' into {}", spec.branch, spec.into),
                &spec.branch_commit,
            ]),
        };
        let (ending, result) = self
            .run_write(ctx, main, &argv, true, Default::default())
            .await;
        let cleanup = cleanup_ctx(ctx);
        let path = self
            .path_to_head(&cleanup, main, Some(&spec.into_commit))
            .await
            .unwrap_or_default();
        let merge = path.iter().position(|commit| match spec.mode {
            MergeMode::FfOnly => commit[0] == spec.branch_commit,
            MergeMode::NoFf => commit[1..] == [&*spec.into_commit, &*spec.branch_commit],
        });
        if let Some(position) = merge {
            let on_target = self.branch(&cleanup, main).await.ok().flatten().as_deref()
                == Some(&spec.into)
                && self.operation(&cleanup, main).await.ok() == Some(None);
            // A hook may commit on top of a merge that ended well.
            if crate::outcome::proven(ending, on_target, on_target && position == 0) {
                return Ok(path[position][0].clone());
            }
        }
        let error = result
            .err()
            .unwrap_or_else(|| GitError::Unknown("merge did not complete".into()));
        let mut conflicts = self
            .conflicts(&cleanup, main)
            .await
            .unwrap_or_default()
            .into_iter()
            .collect::<Vec<_>>();
        conflicts.sort();
        let paths = conflicts
            .into_iter()
            // Keep runtime paths complete. The daemon owns the wire limit and
            // needs every item to compute Conflict.omitted; paths aren't display
            // fields and must never be cut with an ellipsis (S14).
            .map(|p| String::from_utf8_lossy(&p).into_owned())
            .collect::<Vec<_>>();
        let abort = if self.operation(&cleanup, main).await.ok().flatten()
            == Some(atrium_protocol::git::GitOperation::Merge)
        {
            self.run(
                &cleanup,
                main,
                &args(&["merge", "--abort"]),
                true,
                None,
                &[],
            )
            .await
            .is_ok()
        } else {
            true
        };
        let clean = abort
            && self
                .head(&cleanup, main)
                .await
                .is_ok_and(|h| h.as_deref() == Some(&spec.into_commit))
            && self.clean_status(&cleanup, main).await.unwrap_or(false)
            && self.operation(&cleanup, main).await.ok() == Some(None);
        if !paths.is_empty() {
            return Err(GitError::Conflict {
                paths,
                cleaned: clean,
            });
        }
        Err(cleaned(error, clean))
    }
}
