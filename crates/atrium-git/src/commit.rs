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
            if self.head(ctx, wt).await? != req.expected_head {
                return Err(GitError::HeadMoved);
            }
            let indexed = self.validate_files(ctx, wt, paths).await?;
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
                let snapshot = self.snapshot_paths(ctx, wt, Some(paths)).await?;
                let mut argv = self
                    .diff_args(ctx, wt, Some(head), "--name-status", &snapshot.env)
                    .await?;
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
            let before = self.index_state(ctx, wt).await?;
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
        let mut ending = crate::outcome::End::NotStarted;
        let result = async {
            if !added.is_empty() {
                let argv = args(&[
                    "add",
                    "--intent-to-add",
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ]);
                use std::os::unix::ffi::OsStrExt;
                let input = added
                    .iter()
                    .flat_map(|p| p.as_os_str().as_bytes().iter().copied().chain([0]))
                    .collect();
                self.run(ctx, wt, &argv, false, Some(input), &[]).await?;
            }
            if self.head(ctx, wt).await? != req.expected_head {
                return Err(GitError::HeadMoved);
            }
            let pathspec = tempfile::NamedTempFile::new().map_err(GitError::Spawn)?;
            let mut data = Vec::new();
            for p in paths {
                let mut literal = std::ffi::OsString::from(":(top,literal)");
                literal.push(p);
                use std::os::unix::ffi::OsStrExt;
                data.extend_from_slice(literal.as_bytes());
                data.push(0);
            }
            std::fs::write(pathspec.path(), data).map_err(GitError::Spawn)?;
            let mut argv = args(&["commit", "--only", "-F", "-", "--pathspec-file-nul"]);
            let mut option = std::ffi::OsString::from("--pathspec-from-file=");
            option.push(pathspec.path());
            argv.push(option);
            let (end, output) = self
                .run_write(
                    ctx,
                    wt,
                    &argv,
                    true,
                    Some(req.message.as_bytes().to_vec()),
                    &[],
                )
                .await;
            ending = end;
            output?;
            self.head(&cleanup_ctx(ctx), wt)
                .await?
                .ok_or_else(|| GitError::Unknown("commit succeeded without HEAD".into()))
        }
        .await;
        let cleanup = cleanup_ctx(ctx);
        let observed = self.head(&cleanup, wt).await;

        if let Ok(Some(head)) = &observed {
            let range = req
                .expected_head
                .as_ref()
                .map_or_else(|| head.clone(), |old| format!("{old}..{head}"));
            let chain = self
                .text(
                    &cleanup,
                    wt,
                    &[
                        "rev-list",
                        "--reverse",
                        "--first-parent",
                        "--parents",
                        &range,
                    ],
                )
                .await
                .unwrap_or_default();
            if let Some(line) = chain.lines().next() {
                let fields: Vec<_> = line.split_whitespace().collect();
                let parents_match = fields.get(1).copied() == req.expected_head.as_deref()
                    && fields.len() == if req.expected_head.is_some() { 2 } else { 1 };
                if let Some(candidate) = fields.first() {
                    let message = self
                        .text(&cleanup, wt, &["show", "-s", "--format=%B", candidate])
                        .await;
                    let names = self
                        .text(
                            &cleanup,
                            wt,
                            &[
                                "diff-tree",
                                "--root",
                                "--no-commit-id",
                                "--name-only",
                                "-r",
                                "-z",
                                candidate,
                            ],
                        )
                        .await;
                    use std::os::unix::ffi::OsStrExt;
                    let exact_paths = names.is_ok_and(|names| {
                        let actual: std::collections::HashSet<_> = names
                            .as_bytes()
                            .split(|b| *b == 0)
                            .filter(|p| !p.is_empty())
                            .map(|p| p.to_vec())
                            .collect();
                        let selected: std::collections::HashSet<_> = paths
                            .iter()
                            .map(|p| p.as_os_str().as_bytes().to_vec())
                            .collect();
                        actual == selected
                    });
                    if crate::outcome::proven(
                        ending,
                        parents_match,
                        parents_match
                            && *candidate == head
                            && exact_paths
                            && message.is_ok_and(|message| {
                                message.trim_end_matches('\n') == req.message.trim_end_matches('\n')
                            }),
                    ) {
                        return Ok((*candidate).into());
                    }
                }
            }
        }
        match result {
            Ok(_) => Err(GitError::Unknown(
                "commit could not be attributed to this operation".into(),
            )),
            Err(error) => {
                if matches!(error, GitError::HeadMoved) {
                    return Err(error);
                }
                if observed
                    .as_ref()
                    .is_ok_and(|head| head != &req.expected_head)
                {
                    return Err(match ending {
                        crate::outcome::End::Nonzero => cleaned(error, false),
                        _ => GitError::Unknown("HEAD moved without proof of our commit".into()),
                    });
                }
                if !observed.is_ok_and(|head| head == req.expected_head) {
                    return Err(cleaned(error, false));
                }
                let mut ok = true;
                if !added.is_empty() {
                    let argv = args(&["update-index", "--force-remove", "-z", "--stdin"]);
                    use std::os::unix::ffi::OsStrExt;
                    let input = added
                        .iter()
                        .flat_map(|p| p.as_os_str().as_bytes().iter().copied().chain([0]))
                        .collect();
                    ok = self
                        .run(&cleanup, wt, &argv, false, Some(input), &[])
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
