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
        if mode == MergeMode::FfOnly
            && self
                .optional(
                    ctx,
                    main,
                    &["merge-base", "--is-ancestor", &into_commit, &branch_commit],
                )
                .await?
                .is_none()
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
        let (ending, result) = self.run_write(ctx, main, &argv, true, None, &[]).await;
        let cleanup = cleanup_ctx(ctx);
        if let Ok(Some(head)) = self.head(&cleanup, main).await {
            let parents = self
                .text(&cleanup, main, &["rev-list", "--parents", "-n", "1", &head])
                .await
                .unwrap_or_default();
            let fields: Vec<_> = parents.split_whitespace().collect();
            let shape = match spec.mode {
                MergeMode::FfOnly => head == spec.branch_commit,
                MergeMode::NoFf => {
                    fields
                        == [
                            head.as_str(),
                            spec.into_commit.as_str(),
                            spec.branch_commit.as_str(),
                        ]
                }
            };
            let proof = shape
                && self.branch(&cleanup, main).await.ok().flatten().as_deref() == Some(&spec.into)
                && self.operation(&cleanup, main).await.ok() == Some(None);
            if crate::outcome::proven(ending, proof, proof) {
                return Ok(head);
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
