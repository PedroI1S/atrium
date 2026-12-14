use crate::{GIT_MIN_VERSION, Git, GitCtx, GitError, Repo, RepoInfo, WorktreeEntry, runner::args};
use atrium_protocol::limits::{MAX_PATH_BYTES, MAX_REF_BYTES};
use std::{
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

pub(crate) fn semantic(s: &str) -> Result<(), GitError> {
    if s.is_empty()
        || s.len() > MAX_REF_BYTES
        || s.starts_with('-')
        || s.bytes().any(|b| b.is_ascii_control())
    {
        return Err(GitError::Invalid("invalid ref".into()));
    }
    Ok(())
}
impl Git {
    pub(crate) async fn text(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        argv: &[&str],
    ) -> Result<String, GitError> {
        let out = self.run(ctx, wt, &args(argv), false, None, &[]).await?;
        if out.overflow {
            return Err(GitError::Precondition("git output exceeded limit".into()));
        }
        String::from_utf8(out.bytes)
            .map(|mut s| {
                if s.ends_with('\n') {
                    s.pop();
                }
                s
            })
            .map_err(|_| GitError::Precondition("non UTF-8 git response".into()))
    }
    pub(crate) async fn optional(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        argv: &[&str],
    ) -> Result<Option<String>, GitError> {
        match self.text(ctx, wt, argv).await {
            Ok(s) => Ok(Some(s)),
            Err(GitError::Failed { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }
    pub(crate) async fn head(&self, ctx: &GitCtx, wt: &Path) -> Result<Option<String>, GitError> {
        match self.text(ctx, wt, &["rev-parse", "--verify", "HEAD"]).await {
            Ok(head) => Ok(Some(head)),
            Err(error @ GitError::Failed { .. }) => {
                let reference = match self
                    .text(ctx, wt, &["symbolic-ref", "--quiet", "HEAD"])
                    .await
                {
                    Ok(reference) => reference,
                    Err(_) => return Err(error),
                };
                match self
                    .run(
                        ctx,
                        wt,
                        &args(&["show-ref", "--verify", "--quiet", &reference]),
                        false,
                        None,
                        &[],
                    )
                    .await
                {
                    Err(GitError::Failed { code: Some(1), .. }) => Ok(None),
                    Err(e) => Err(e),
                    Ok(_) => Err(error),
                }
            }
            Err(e) => Err(e),
        }
    }
    pub(crate) async fn branch(&self, ctx: &GitCtx, wt: &Path) -> Result<Option<String>, GitError> {
        let branch = self.text(ctx, wt, &["branch", "--show-current"]).await?;
        Ok((!branch.is_empty()).then_some(branch))
    }
    pub(crate) async fn check_branch(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        branch: &str,
    ) -> Result<(), GitError> {
        semantic(branch)?;
        self.text(
            ctx,
            wt,
            &["check-ref-format", &format!("refs/heads/{branch}")],
        )
        .await
        .map_err(|e| match e {
            GitError::Failed { .. } => GitError::Invalid("invalid branch".into()),
            e => e,
        })?;
        Ok(())
    }
    pub(crate) async fn resolve_at(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        name: &str,
    ) -> Result<String, GitError> {
        semantic(name)?;
        self.text(
            ctx,
            wt,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{name}^{{commit}}"),
            ],
        )
        .await
    }
    pub(crate) async fn discover_impl(
        &self,
        ctx: &GitCtx,
        path: &Path,
    ) -> Result<RepoInfo, GitError> {
        if path.as_os_str().len() > MAX_PATH_BYTES {
            return Err(GitError::Invalid("repository path too large".into()));
        }
        let version = self.text(ctx, path, &["--version"]).await?;
        let numbers: Vec<u32> = version
            .trim_start_matches("git version ")
            .split('.')
            .take(3)
            .map(|s| {
                s.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect();
        let version = (
            *numbers.first().unwrap_or(&0),
            *numbers.get(1).unwrap_or(&0),
            *numbers.get(2).unwrap_or(&0),
        );
        if (version.0, version.1) < GIT_MIN_VERSION {
            return Err(GitError::VersionTooOld(version));
        }
        let common = self
            .run(
                ctx,
                path,
                &args(&["rev-parse", "--path-format=absolute", "--git-common-dir"]),
                false,
                None,
                &[],
            )
            .await
            .map_err(|e| match e {
                GitError::Failed { .. } => GitError::NotARepository,
                e => e,
            })?;
        let mut bytes = common.bytes;
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        let common_dir = std::fs::canonicalize(PathBuf::from(OsString::from_vec(bytes)))
            .map_err(GitError::Spawn)?;
        let mut repo = Repo {
            main: path.into(),
            common_dir,
        };
        let entries = self.worktrees(ctx, &repo).await?;
        repo.main = entries
            .first()
            .filter(|e| !e.bare)
            .ok_or(GitError::NotARepository)?
            .path
            .clone();
        let top = self
            .run(
                ctx,
                path,
                &args(&["rev-parse", "--show-toplevel"]),
                false,
                None,
                &[],
            )
            .await?;
        let mut bytes = top.bytes;
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        let top = std::fs::canonicalize(PathBuf::from(OsString::from_vec(bytes)))
            .map_err(GitError::Spawn)?;
        let mut git_dir = self
            .run(
                ctx,
                path,
                &args(&["rev-parse", "--absolute-git-dir"]),
                false,
                None,
                &[],
            )
            .await?
            .bytes;
        if git_dir.last() == Some(&b'\n') {
            git_dir.pop();
        }
        if OsString::from_vec(git_dir) == repo.common_dir.as_os_str() {
            repo.main = top.clone();
        }
        Ok(RepoInfo {
            is_main: top == repo.main,
            head: self.head(ctx, path).await?,
            branch: self.branch(ctx, path).await?,
            repo,
            version,
        })
    }
    pub(crate) async fn worktrees_impl(
        &self,
        ctx: &GitCtx,
        repo: &Repo,
    ) -> Result<Vec<WorktreeEntry>, GitError> {
        let output = self
            .run(
                ctx,
                &repo.main,
                &args(&["worktree", "list", "--porcelain", "-z"]),
                false,
                None,
                &[],
            )
            .await?;
        if output.overflow {
            return Err(GitError::Precondition("worktree list too large".into()));
        }
        let mut entries = Vec::new();
        let mut current: Option<WorktreeEntry> = None;
        for field in output.bytes.split(|b| *b == 0) {
            if let Some(path) = field.strip_prefix(b"worktree ") {
                if let Some(entry) = current.take() {
                    entries.push(entry);
                }
                // Runtime entries are not wire responses. Preserve oversized
                // fields so discovery can omit the entry and count it (S14).
                current = Some(WorktreeEntry {
                    path: PathBuf::from(OsString::from_vec(path.to_vec())),
                    head: None,
                    branch: None,
                    bare: false,
                    locked: false,
                    prunable: false,
                });
            } else if let Some(e) = current.as_mut() {
                if let Some(head) = field.strip_prefix(b"HEAD ")
                    && head.iter().any(|b| *b != b'0')
                {
                    e.head = Some(String::from_utf8_lossy(head).into_owned());
                }
                if let Some(branch) = field.strip_prefix(b"branch refs/heads/") {
                    e.branch = String::from_utf8(branch.to_vec()).ok();
                }
                e.bare |= field == b"bare";
                e.locked |= field.starts_with(b"locked");
                e.prunable |= field.starts_with(b"prunable");
            }
        }
        if let Some(e) = current {
            entries.push(e);
        }
        if let Some(first) = entries.first_mut().filter(|e| !e.bare)
            && std::fs::canonicalize(&first.path).ok().as_ref() == Some(&repo.common_dir)
        {
            let configured = self
                .optional(
                    ctx,
                    &repo.main,
                    &["config", "--path", "--get", "core.worktree"],
                )
                .await?;
            if let Some(configured) = configured {
                first.path = std::fs::canonicalize(repo.common_dir.join(configured))
                    .map_err(GitError::Spawn)?;
            } else {
                // From the main checkout Git can identify its toplevel;
                // from a linked checkout the separate main is unknowable.
                let gitdir = self
                    .text(ctx, &repo.main, &["rev-parse", "--absolute-git-dir"])
                    .await?;
                if Path::new(&gitdir) != repo.common_dir {
                    return Err(GitError::Precondition(
                        "main checkout unavailable: separate git directory has no core.worktree"
                            .into(),
                    ));
                }
                first.path = std::fs::canonicalize(
                    self.text(ctx, &repo.main, &["rev-parse", "--show-toplevel"])
                        .await?,
                )
                .map_err(GitError::Spawn)?;
            }
        }
        Ok(entries)
    }
}
