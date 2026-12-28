use crate::{
    GIT_MIN_VERSION, Git, GitCtx, GitError, Repo, RepoInfo, WorktreeEntry,
    changes::cut,
    runner::{args, cut_tail},
};
use atrium_protocol::limits::{MAX_PATH_BYTES, MAX_REF_BYTES, MAX_TEXT_BYTES};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// A ref's name in a message. At most two of them and a `reason`'s worth of
/// text fit into `MAX_TEXT_BYTES` (S14), so that a message is never cut at its
/// end, where it says what to do.
pub(crate) fn shown(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    cut(name.trim_end_matches('\n'), MAX_TEXT_BYTES / 4)
}
/// Why git failed, in a message: the end of what it said.
pub(crate) fn reason(error: &GitError) -> String {
    let text = match error {
        GitError::Failed { stderr_tail, .. } if !stderr_tail.trim().is_empty() => {
            stderr_tail.trim_end().to_owned()
        }
        error => error.to_string(),
    };
    let end = cut_tail(&text, MAX_TEXT_BYTES / 2 - '…'.len_utf8());
    if end.len() < text.len() {
        return format!("…{end}");
    }
    end
}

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
    /// The one path a command prints, whatever its bytes.
    pub(crate) async fn path(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        argv: &[&str],
    ) -> Result<PathBuf, GitError> {
        let out = self.run(ctx, wt, &args(argv), false, None, &[]).await?;
        let bytes = out.bytes.strip_suffix(b"\n").unwrap_or(&out.bytes);
        Ok(OsString::from_vec(bytes.to_vec()).into())
    }
    /// A file of this worktree's git folder, wherever git keeps it.
    pub(crate) async fn git_path(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        name: &str,
    ) -> Result<PathBuf, GitError> {
        let argv = ["rev-parse", "--path-format=absolute", "--git-path", name];
        self.path(ctx, wt, &argv).await
    }
    pub(crate) async fn common_dir(&self, ctx: &GitCtx, wt: &Path) -> Result<PathBuf, GitError> {
        let argv = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        let path = self.path(ctx, wt, &argv).await?;
        std::fs::canonicalize(path).map_err(GitError::Spawn)
    }
    async fn git_dir(&self, ctx: &GitCtx, wt: &Path) -> Result<PathBuf, GitError> {
        let path = self
            .path(ctx, wt, &["rev-parse", "--absolute-git-dir"])
            .await?;
        std::fs::canonicalize(path).map_err(GitError::Spawn)
    }
    /// `None` is any failure of git, not proof that something doesn't exist.
    /// Only for what is shown, or where git itself checks again as it writes.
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
    /// What `git config` with these arguments finds. It exits 1 if nothing
    /// matches; any other failure is an error.
    pub(crate) async fn config(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        argv: &[&str],
    ) -> Result<Option<String>, GitError> {
        match self.text(ctx, wt, &[&["config"], argv].concat()).await {
            Ok(s) => Ok(Some(s)),
            Err(GitError::Failed { code: Some(1), .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// The same for a list, whose entries may be of any bytes; empty if nothing
    /// matches.
    pub(crate) async fn config_list(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        argv: &[&str],
    ) -> Result<Vec<u8>, GitError> {
        let argv = [&["config"], argv].concat();
        match self.listing(ctx, wt, &argv, None, &vec![]).await {
            Err(GitError::Failed { code: Some(1), .. }) => Ok(vec![]),
            result => result,
        }
    }
    /// What a symbolic ref points to, even if that doesn't exist, for a
    /// message. `None` is an ordinary ref or none at all; git exits with
    /// another code than 1 for a ref it can't read.
    async fn symbolic_target(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        reference: &OsStr,
    ) -> Result<Option<String>, GitError> {
        let mut argv = args(&["symbolic-ref", "--quiet", "--"]);
        argv.push(reference.into());
        match self.run(ctx, wt, &argv, false, None, &[]).await {
            Ok(out) => Ok(Some(shown(&out.bytes))),
            Err(GitError::Failed { code: Some(1), .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }
    /// Refuses a symbolic ref, dangling or not, and one that git can't read.
    /// The ref may still change before a write, so every write needs
    /// `--no-deref` as well.
    pub(crate) async fn refuse_symbolic(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        reference: impl AsRef<OsStr>,
    ) -> Result<(), GitError> {
        let reference = reference.as_ref();
        let name = shown(reference.as_bytes());
        match self.symbolic_target(ctx, wt, reference).await {
            Ok(None) => Ok(()),
            Ok(Some(target)) => Err(GitError::Precondition(format!(
                "{name} is a symbolic ref to {target}, so writing it could change that \
                 ref; nothing was changed. Remove the symbolic ref with \
                 `git symbolic-ref --delete`, or use another branch"
            ))),
            Err(error @ GitError::Failed { code: Some(_), .. }) => {
                Err(GitError::Precondition(format!(
                    "git can't read {name}; nothing was changed. Check the repository with \
                     `git fsck` and try again: {}",
                    reason(&error)
                )))
            }
            Err(e) => Err(e),
        }
    }
    /// Succeeds only if the ref doesn't exist. `verify` decides it with the ref
    /// locked, and fails if the ref exists or can't be read. Git 2.39 passes a
    /// dangling symbolic ref there, so that is asked first.
    pub(crate) async fn prove_absent(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        reference: &str,
    ) -> Result<(), GitError> {
        if let Some(target) = self.symbolic_target(ctx, wt, OsStr::new(reference)).await? {
            return Err(GitError::Precondition(format!(
                "it is now a symbolic ref to {target}"
            )));
        }
        let input = format!("option no-deref\nverify {reference}\n");
        let argv = args(&["update-ref", "--stdin"]);
        self.run(ctx, wt, &argv, false, Some(input.into_bytes()), &[])
            .await?;
        Ok(())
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
                    Err(GitError::Failed { .. }) => return Err(error),
                    Err(e) => return Err(e),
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
        // Git makes no branch of this name, and takes it for the checkout's
        // `HEAD` where a branch is meant.
        if branch == "HEAD" {
            return Err(GitError::Invalid("a branch can't be named HEAD".into()));
        }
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
        self.commit_of(ctx, wt, name).await
    }
    /// The commit of a branch whose name has passed `check_branch`. The cap is
    /// the name's: `refs/heads/` doesn't count.
    pub(crate) async fn branch_tip(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        branch: &str,
    ) -> Result<String, GitError> {
        self.commit_of(ctx, wt, &format!("refs/heads/{branch}"))
            .await
    }
    async fn commit_of(&self, ctx: &GitCtx, wt: &Path, name: &str) -> Result<String, GitError> {
        let commit = format!("{name}^{{commit}}");
        let argv = ["rev-parse", "--verify", "--end-of-options", &commit];
        self.text(ctx, wt, &argv).await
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
        let mut repo = Repo {
            main: path.into(),
            common_dir: self.common_dir(ctx, path).await.map_err(|e| match e {
                GitError::Failed { .. } => GitError::NotARepository,
                e => e,
            })?,
        };
        let entries = self.worktrees(ctx, &repo).await?;
        repo.main = entries
            .first()
            .filter(|e| !e.bare)
            .ok_or(GitError::NotARepository)?
            .path
            .clone();
        let top = self
            .path(ctx, path, &["rev-parse", "--show-toplevel"])
            .await?;
        let top = std::fs::canonicalize(top).map_err(GitError::Spawn)?;
        let git_dir = self.git_dir(ctx, path).await?;
        if git_dir == repo.common_dir {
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
        // With a git folder of its own, git lists that folder as the main
        // checkout.
        if let Some(first) = entries.first_mut().filter(|e| !e.bare)
            && std::fs::canonicalize(&first.path).ok().as_ref() == Some(&repo.common_dir)
        {
            let unavailable =
                |why: &str| GitError::Precondition(format!("main checkout unavailable: {why}"));
            let key = ["config", "--path", "--get", "core.worktree"];
            let main = match self.path(ctx, &repo.main, &key).await {
                Ok(configured) => repo.common_dir.join(configured),
                Err(GitError::Failed { code: Some(1), .. }) => {
                    // From the main checkout Git can identify its toplevel;
                    // from a linked checkout the separate main is unknowable.
                    if self.git_dir(ctx, &repo.main).await? != repo.common_dir {
                        return Err(unavailable("separate git directory has no core.worktree"));
                    }
                    self.path(ctx, &repo.main, &["rev-parse", "--show-toplevel"])
                        .await?
                }
                Err(e) => return Err(e),
            };
            first.path = std::fs::canonicalize(&main)
                .map_err(|e| unavailable(&format!("{}: {e}", main.display())))?;
        }
        Ok(entries)
    }
}
