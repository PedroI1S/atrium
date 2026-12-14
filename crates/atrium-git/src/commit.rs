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
        let (before, added) = async {
            if let Some(head) = &req.expected_head {
                crate::repository::semantic(head)?;
            }
            if self.head(ctx, wt).await.map_err(|e| cleaned(e, true))? != req.expected_head {
                return Err(GitError::HeadMoved);
            }
            let indexed = self
                .validate_files(ctx, wt, paths)
                .await
                .map_err(|e| cleaned(e, true))?;
            for path in paths {
                use std::os::unix::ffi::OsStrExt;
                let mut prefix = path.as_os_str().as_bytes().to_vec();
                prefix.push(b'/');
                if indexed.iter().any(|entry| {
                    entry.starts_with(&prefix) && !req.files.contains(&crate::changes::id(entry))
                }) {
                    return Err(GitError::Invalid(
                        "directory replacement requires all removed file ids".into(),
                    ));
                }
            }
            if let Some(head) = &req.expected_head {
                let staged = self
                    .run(
                        ctx,
                        wt,
                        &args(&[
                            "diff",
                            "--cached",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-color",
                            "--find-renames",
                            "--name-status",
                            "-z",
                            head,
                        ]),
                        false,
                        None,
                        &[],
                    )
                    .await?;
                let mut fields = staged.bytes.split(|b| *b == 0);
                while let Some(kind) = fields.next() {
                    if kind.is_empty() {
                        continue;
                    }
                    let old = fields.next().unwrap_or_default();
                    if kind.starts_with(b"R") {
                        let new = fields.next().unwrap_or_default();
                        if req.files.contains(&crate::changes::id(old))
                            != req.files.contains(&crate::changes::id(new))
                        {
                            return Err(GitError::Invalid(
                                "a rename requires both file ids".into(),
                            ));
                        }
                    }
                }
                let snapshot = self
                    .snapshot_paths(ctx, wt, Some(paths))
                    .await
                    .map_err(|e| cleaned(e, true))?;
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
                        let selected =
                            |bytes: &[u8]| req.files.contains(&crate::changes::id(bytes));
                        if selected(old) != selected(new) {
                            return Err(GitError::Invalid(
                                "a rename requires both file ids".into(),
                            ));
                        }
                    } else if kind.starts_with(b"C") {
                        fields.next();
                    }
                }
            }
            let before = self
                .index_state(ctx, wt)
                .await
                .map_err(|e| cleaned(e, true))?;
            let mut added = Vec::new();
            for path in paths {
                use std::os::unix::ffi::OsStrExt;
                if !indexed.contains(path.as_os_str().as_bytes())
                    && std::fs::symlink_metadata(wt.join(path)).is_ok()
                {
                    added.push(path.clone());
                }
            }
            Ok::<_, GitError>((before, added))
        }
        .await
        .map_err(|e| cleaned(e, true))?;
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
            argv.extend(paths.iter().map(|p| {
                let mut literal = std::ffi::OsString::from(":(top,literal)");
                literal.push(p);
                literal
            }));
            self.run(
                ctx,
                wt,
                &argv,
                true,
                Some(req.message.as_bytes().to_vec()),
                &[],
            )
            .await?;
            self.head(&cleanup_ctx(ctx), wt)
                .await?
                .ok_or_else(|| GitError::Unknown("commit succeeded without HEAD".into()))
        }
        .await;
        match result {
            Ok(head) if Some(&head) != req.expected_head.as_ref() => {
                let cleanup = cleanup_ctx(ctx);
                let parents = self
                    .text(&cleanup, wt, &["rev-list", "--parents", "-n", "1", &head])
                    .await?;
                let mut fields = parents.split_whitespace();
                fields.next();
                if fields.next() == req.expected_head.as_deref() && fields.next().is_none() {
                    Ok(head)
                } else {
                    Err(GitError::Unknown(
                        "commit's new HEAD has unexpected parents".into(),
                    ))
                }
            }
            Ok(_) => Err(GitError::Unknown("commit did not advance HEAD".into())),
            Err(error) => {
                let cleanup = cleanup_ctx(ctx);
                let observed = self.head(&cleanup, wt).await;
                if let Ok(Some(head)) = &observed
                    && Some(head) != req.expected_head.as_ref()
                {
                    let parents = self
                        .text(&cleanup, wt, &["rev-list", "--parents", "-n", "1", head])
                        .await?;
                    let mut fields = parents.split_whitespace();
                    fields.next();
                    if fields.next() == req.expected_head.as_deref() && fields.next().is_none() {
                        return Ok(head.clone());
                    }
                    return Err(cleaned(error, false));
                }
                if !observed.is_ok_and(|head| head == req.expected_head) {
                    return Err(cleaned(error, false));
                }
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
