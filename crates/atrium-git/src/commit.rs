use crate::{Git, GitCtx, GitError, runner::args};
use atrium_protocol::git::CommitRequest;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
pub(crate) fn cleanup_ctx(ctx: &GitCtx) -> GitCtx {
    GitCtx {
        owner: ctx.owner.clone(),
        deadline: Instant::now() + Duration::from_secs(8),
        cancel: Default::default(),
    }
}
pub(crate) fn cleaned(error: GitError, clean: bool) -> GitError {
    match error {
        GitError::Failed {
            code, stderr_tail, ..
        } => GitError::Failed {
            code,
            stderr_tail,
            cleaned: clean,
        },
        GitError::Timeout { .. } => GitError::Timeout { cleaned: clean },
        GitError::Cancelled { .. } => GitError::Cancelled { cleaned: clean },
        other => other,
    }
}
impl Git {
    pub(crate) async fn index_state(&self, ctx: &GitCtx, wt: &Path) -> Result<Vec<u8>, GitError> {
        let out = self
            .run(
                ctx,
                wt,
                &args(&["ls-files", "--stage", "--debug", "-z"]),
                false,
                None,
                &[],
            )
            .await?;
        if out.overflow {
            return Err(GitError::Precondition("index too large to verify".into()));
        }
        // Compare staged entries and persistent index flags. Stat-cache
        // refreshes are harmless; intent-to-add and skip-worktree changes are not.
        let mut state = Vec::new();
        let mut cursor = 0;
        while cursor < out.bytes.len() {
            let end = out.bytes[cursor..]
                .iter()
                .position(|b| *b == 0)
                .ok_or_else(|| GitError::Unknown("malformed index listing".into()))?
                + cursor;
            state.extend_from_slice(&out.bytes[cursor..=end]);
            cursor = end + 1;
            let start = out.bytes[cursor..]
                .windows(7)
                .position(|w| w == b"flags: ")
                .ok_or_else(|| GitError::Unknown("missing index flags".into()))?
                + cursor
                + 7;
            let end = out.bytes[start..]
                .iter()
                .position(|b| *b == b'\n')
                .ok_or_else(|| GitError::Unknown("incomplete index flags".into()))?
                + start;
            let flags = u32::from_str_radix(&String::from_utf8_lossy(&out.bytes[start..end]), 16)
                .map_err(|_| GitError::Unknown("invalid index flags".into()))?;
            state.extend_from_slice(&(flags & 0x6000_8000).to_le_bytes());
            cursor = end + 1;
        }
        Ok(state)
    }
    pub(crate) async fn commit_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        req: &CommitRequest,
        paths: &[PathBuf],
    ) -> Result<String, GitError> {
        if let Some(head) = &req.expected_head {
            crate::repository::semantic(head)?;
        }
        if self.head(ctx, wt).await? != req.expected_head {
            return Err(GitError::HeadMoved);
        }
        for path in paths {
            self.validate_file(ctx, wt, path).await?;
        }
        if let Some(head) = &req.expected_head {
            let snapshot = self.snapshot(ctx, wt).await?;
            let mut argv = self.diff_args(ctx, wt, Some(head), "--name-status").await?;
            argv.extend(args(&["-z", "--"]));
            let names = self.run(ctx, wt, &argv, false, None, &snapshot.env).await?;
            if names.overflow {
                return Err(GitError::Precondition("rename listing too large".into()));
            }
            let mut fields = names.bytes.split(|b| *b == 0);
            while let Some(kind) = fields.next() {
                if kind.is_empty() {
                    continue;
                }
                let old = fields.next().unwrap_or_default();
                if kind.starts_with(b"R") {
                    let new = fields.next().unwrap_or_default();
                    let selected = |bytes: &[u8]| req.files.contains(&crate::changes::id(bytes));
                    if selected(old) != selected(new) {
                        return Err(GitError::Invalid("a rename requires both file ids".into()));
                    }
                } else if kind.starts_with(b"C") {
                    fields.next();
                }
            }
        }
        let before = self.index_state(ctx, wt).await?;
        let mut added = Vec::new();
        for path in paths {
            let mut argv = args(&["ls-files", "--error-unmatch", "--"]);
            argv.push(path.clone().into_os_string());
            match self.run(ctx, wt, &argv, false, None, &[]).await {
                Ok(_) => (),
                Err(GitError::Failed { .. })
                    if std::fs::symlink_metadata(wt.join(path)).is_ok() =>
                {
                    added.push(path.clone())
                }
                Err(GitError::Failed { .. }) => (),
                Err(e) => return Err(e),
            }
        }
        let result = async {
            if !added.is_empty() {
                let mut argv = args(&["add", "--intent-to-add", "--"]);
                argv.extend(added.iter().map(|p| p.as_os_str().to_owned()));
                self.run(ctx, wt, &argv, false, None, &[]).await?;
            }
            if self.head(ctx, wt).await? != req.expected_head {
                return Err(GitError::HeadMoved);
            }
            let mut argv = args(&["commit", "--only", "-F", "-", "--"]);
            argv.extend(paths.iter().map(|p| p.as_os_str().to_owned()));
            self.run(
                ctx,
                wt,
                &argv,
                true,
                Some(req.message.as_bytes().to_vec()),
                &[],
            )
            .await?;
            self.head(ctx, wt)
                .await?
                .ok_or_else(|| GitError::Unknown("commit succeeded without HEAD".into()))
        }
        .await;
        match result {
            Ok(head) => Ok(head),
            Err(error) => {
                let cleanup = cleanup_ctx(ctx);
                let mut ok = true;
                if !added.is_empty() {
                    let mut argv = args(&["update-index", "--force-remove", "--"]);
                    argv.extend(added.iter().map(|p| p.as_os_str().to_owned()));
                    ok = self
                        .run(&cleanup, wt, &argv, false, None, &[])
                        .await
                        .is_ok();
                }
                let head = self.head(&cleanup, wt).await;
                let index = self.index_state(&cleanup, wt).await;
                let clean = ok
                    && head.is_ok_and(|h| h == req.expected_head)
                    && index.is_ok_and(|i| i == before);
                Err(cleaned(error, clean))
            }
        }
    }
}
