use crate::{Git, GitCtx, GitError, PushSpec, runner::args};
use atrium_protocol::limits::{MAX_PATH_BYTES, MAX_REMOTE_NAME_BYTES};
use std::path::Path;
fn pre(s: &str) -> GitError {
    GitError::Precondition(s.into())
}
pub(crate) fn url_valid(url: &str) -> bool {
    !url.is_empty()
        && url.len() <= MAX_PATH_BYTES
        && !url.starts_with('-')
        && !url.chars().any(char::is_control)
        && !url.starts_with("ext::")
        && !url.starts_with("fd::")
}
impl Git {
    pub(crate) async fn push_spec_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        remote: Option<&str>,
    ) -> Result<PushSpec, GitError> {
        let branch = self
            .branch(ctx, wt)
            .await?
            .ok_or_else(|| pre("detached HEAD"))?;
        self.check_branch(ctx, wt, &branch).await?;
        let commit = self
            .head(ctx, wt)
            .await?
            .ok_or_else(|| pre("unborn HEAD"))?;
        let remote = match remote {
            Some(s) => s.to_owned(),
            None => self
                .optional(
                    ctx,
                    wt,
                    &["config", "--get", &format!("branch.{branch}.remote")],
                )
                .await?
                .unwrap_or_else(|| "origin".into()),
        };
        if remote.len() > MAX_REMOTE_NAME_BYTES {
            return Err(GitError::Invalid("remote name too large".into()));
        }
        if remote.is_empty()
            || remote.starts_with('-')
            || !remote
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(pre("invalid configured remote"));
        }
        if !self
            .text(ctx, wt, &["remote"])
            .await?
            .lines()
            .any(|name| name == remote)
        {
            return Err(pre("remote is not configured"));
        }
        if let Some(value) = self
            .optional(
                ctx,
                wt,
                &[
                    "config",
                    "--type=bool",
                    "--get",
                    &format!("remote.{remote}.mirror"),
                ],
            )
            .await?
            && !["false", "no", "off", "0", ""].contains(&value.to_ascii_lowercase().as_str())
        {
            return Err(pre("mirror remote refused"));
        }
        let urls = self
            .text(ctx, wt, &["remote", "get-url", "--push", "--all", &remote])
            .await?;
        let urls: Vec<_> = urls.split('\n').collect();
        if urls.len() != 1 || !url_valid(urls[0]) {
            return Err(pre("remote must have one safe push URL"));
        }
        let url = urls[0].to_owned();
        let keys = self
            .optional(
                ctx,
                wt,
                &["config", "--name-only", "--get-regexp", "^remote\\."],
            )
            .await?
            .unwrap_or_default();
        if keys.lines().any(|key| {
            key.strip_prefix("remote.")
                .and_then(|s| s.rsplit_once('.'))
                .is_some_and(|(name, _)| name == url)
        }) {
            return Err(pre("expanded push URL names a configured remote"));
        }
        for directory in ["remotes", "branches"] {
            let location = self
                .text(
                    ctx,
                    wt,
                    &[
                        "rev-parse",
                        "--path-format=absolute",
                        "--git-path",
                        &format!("{directory}/{url}"),
                    ],
                )
                .await?;
            if std::fs::symlink_metadata(location).is_ok() {
                return Err(pre("expanded push URL names a legacy remote"));
            }
        }
        if let Some(config) = self
            .optional(
                ctx,
                wt,
                &[
                    "config",
                    "--null",
                    "--get-regexp",
                    "^url\\..*\\.(insteadof|pushinsteadof)$",
                ],
            )
            .await?
        {
            for record in config.split('\0') {
                if let Some((_, value)) = record.split_once('\n')
                    && url.starts_with(value)
                {
                    return Err(pre("expanded push URL is not a fixed point"));
                }
            }
        }
        let tracking = format!("refs/remotes/{remote}/{branch}");
        let remote_tip = self
            .optional(
                ctx,
                wt,
                &["rev-parse", "--verify", "--end-of-options", &tracking],
            )
            .await?;
        let commits = if let Some(tip) = &remote_tip {
            self.optional(
                ctx,
                wt,
                &["rev-list", "--count", &format!("{tip}..{commit}")],
            )
            .await?
            .and_then(|s| s.parse().ok())
        } else {
            None
        };
        Ok(PushSpec {
            dest_ref: format!("refs/heads/{branch}"),
            branch,
            commit,
            remote,
            url,
            remote_tip,
            commits,
        })
    }
    pub(crate) async fn push_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        spec: &PushSpec,
    ) -> Result<bool, GitError> {
        if self.push_spec(ctx, wt, Some(&spec.remote)).await? != *spec {
            return Err(GitError::Changed("push"));
        }
        let argv = args(&[
            "-c",
            "push.pushOption=",
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            &spec.url,
            &format!("{}:{}", spec.commit, spec.dest_ref),
        ]);
        match self.run(ctx, wt, &argv, true, None, &[]).await {
            Ok(_) => (),
            Err(GitError::Cancelled { cleaned: false })
            | Err(GitError::Timeout { .. })
            | Err(GitError::Failed { code: None, .. })
            | Err(GitError::Unknown(_)) => {
                return Err(GitError::Unknown(
                    "push was interrupted; remote outcome unknown".into(),
                ));
            }
            Err(e) => return Err(e),
        }
        let cleanup = crate::commit::cleanup_ctx(ctx);
        if !self
            .branch(&cleanup, wt)
            .await
            .is_ok_and(|b| b.as_deref() == Some(&spec.branch))
            || !self
                .head(&cleanup, wt)
                .await
                .is_ok_and(|h| h.as_deref() == Some(&spec.commit))
        {
            return Ok(false);
        }
        let install = async {
            self.text(
                &cleanup,
                wt,
                &[
                    "config",
                    &format!("branch.{}.remote", spec.branch),
                    &spec.remote,
                ],
            )
            .await?;
            self.text(
                &cleanup,
                wt,
                &[
                    "config",
                    &format!("branch.{}.merge", spec.branch),
                    &spec.dest_ref,
                ],
            )
            .await?;
            self.text(
                &cleanup,
                wt,
                &[
                    "update-ref",
                    &format!("refs/remotes/{}/{}", spec.remote, spec.branch),
                    &spec.commit,
                ],
            )
            .await?;
            Ok::<(), GitError>(())
        }
        .await;
        Ok(install.is_ok())
    }
}
