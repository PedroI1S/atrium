use crate::{Git, GitCtx, GitError, runner::Output};
use atrium_protocol::{
    git::PullRequestRequest,
    limits::{MAX_PATH_BYTES, MAX_PR_BODY_BYTES, MAX_PR_TITLE_BYTES},
};
use std::path::Path;
impl Git {
    pub(crate) async fn create_pr_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        req: &PullRequestRequest,
    ) -> Result<String, GitError> {
        crate::repository::semantic(&req.base)?;
        if req.title.is_empty()
            || req.title.len() > MAX_PR_TITLE_BYTES
            || req.body.len() > MAX_PR_BODY_BYTES
            || req.title.contains('\0')
            || req.body.contains('\0')
        {
            return Err(GitError::Invalid("invalid PR title or body".into()));
        }
        let branch = self
            .branch(ctx, wt)
            .await?
            .ok_or_else(|| GitError::Precondition("detached HEAD".into()))?;
        self.check_branch(ctx, wt, &branch).await?;
        let mut command = tokio::process::Command::new("gh");
        command.args([
            "pr", "create", "--base", &req.base, "--head", &branch, "--title", &req.title,
            "--body", &req.body,
        ]);
        if req.draft {
            command.arg("--draft");
        }
        let output: Output = self
            .execute(ctx, wt, command, Default::default(), &[], None)
            .await?;
        let url = String::from_utf8(output.bytes)
            .map_err(|_| GitError::Unknown("PR returned invalid URL".into()))?;
        let url = url.trim();
        if output.overflow
            || url.len() > MAX_PATH_BYTES
            || !url.starts_with("https://")
            || url
                .bytes()
                .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        {
            return Err(GitError::Unknown("PR returned invalid URL".into()));
        }
        Ok(url.into())
    }
}
