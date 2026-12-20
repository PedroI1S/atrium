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
/// The local ref that a fetch refspec stores `reference` in.
fn fetched_into(refspec: &str, reference: &str) -> Option<String> {
    let (from, to) = refspec
        .strip_prefix('+')
        .unwrap_or(refspec)
        .split_once(':')?;
    if to.is_empty() {
        return None;
    }
    let Some((start, end)) = from.split_once('*') else {
        return (from == reference).then(|| to.to_owned());
    };
    let name = reference.strip_prefix(start)?.strip_suffix(end)?;
    Some(to.replacen('*', name, 1))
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
                .config(ctx, wt, &["--get", &format!("branch.{branch}.remote")])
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
            .config(
                ctx,
                wt,
                &["--type=bool", "--get", &format!("remote.{remote}.mirror")],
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
            .config(ctx, wt, &["--name-only", "--get-regexp", "^remote\\."])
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
            .config(
                ctx,
                wt,
                &[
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
        let spec = PushSpec {
            dest_ref: format!("refs/heads/{branch}"),
            branch,
            commit,
            remote,
            url,
            remote_tip,
            commits,
        };
        // Last, so that `push` starts git right after it.
        self.refuse_symbolic_tracking(ctx, wt, &tracking, &spec)
            .await?;
        Ok(spec)
    }
    /// Newer git writes a tracking ref as part of `git push <url>`, through a
    /// symbolic one too, and has no option against it: the one that a fetch
    /// refspec names, of a remote with this push URL. That needn't be the
    /// chosen remote, nor `tracking`, which Atrium writes.
    async fn refuse_symbolic_tracking(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        tracking: &str,
        spec: &PushSpec,
    ) -> Result<(), GitError> {
        self.refuse_symbolic(ctx, wt, tracking).await?;
        let argv = ["--null", "--get-regexp", r"^remote\..*\.fetch$"];
        let refspecs = self.config(ctx, wt, &argv).await?.unwrap_or_default();
        for record in refspecs.split('\0') {
            let Some((key, refspec)) = record.split_once('\n') else {
                continue;
            };
            let Some(written) = fetched_into(refspec, &spec.dest_ref) else {
                continue;
            };
            if written == tracking {
                continue;
            }
            let Err(refusal) = self.refuse_symbolic(ctx, wt, &written).await else {
                continue;
            };
            let remote = key
                .strip_prefix("remote.")
                .and_then(|key| key.strip_suffix(".fetch"))
                .unwrap_or_default();
            let argv = ["remote", "get-url", "--push", "--all", "--", remote];
            if remote == spec.remote
                || self
                    .text(ctx, wt, &argv)
                    .await?
                    .lines()
                    .any(|url| url == spec.url)
            {
                return Err(refusal);
            }
        }
        Ok(())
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
        let tracking = format!("refs/remotes/{}/{}", spec.remote, spec.branch);
        // The ref comes first: if it can't be written, nothing else changes.
        let install = async {
            self.refuse_symbolic(&cleanup, wt, &tracking).await?;
            let argv = ["rev-parse", "--verify", "--end-of-options", &tracking];
            let now = self.optional(&cleanup, wt, &argv).await?;
            // Newer git has moved it already, as part of the push.
            if now.as_ref() != Some(&spec.commit) {
                // An empty old value: the push saw no ref.
                let seen = spec.remote_tip.as_deref().unwrap_or_default();
                let argv = ["update-ref", "--no-deref", &tracking, &spec.commit, seen];
                self.text(&cleanup, wt, &argv).await?;
            }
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
            Ok::<(), GitError>(())
        }
        .await;
        Ok(install.is_ok())
    }
}
