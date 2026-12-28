use crate::{
    Git, GitCtx, GitError,
    patch::exact_path,
    runner::args,
    snapshot::{Snapshot, fields},
};
use atrium_protocol::{git::*, limits::*};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub(crate) fn id(bytes: &[u8]) -> FileId {
    FileId(bytes.iter().map(|b| format!("{b:02x}")).collect())
}
pub(crate) fn cut(s: &str, cap: usize) -> String {
    let escaped = |c: char| match c {
        '"' | '\\' | '\u{08}' | '\u{0c}' | '\n' | '\r' | '\t' => 2,
        '\0'..='\u{1f}' => 6,
        c => c.len_utf8(),
    };
    if s.chars().map(escaped).sum::<usize>() + 2 <= cap {
        return s.into();
    }
    let mut n = 0;
    let mut used = 0;
    let budget = cap.saturating_sub(5);
    for (offset, c) in s.char_indices() {
        let size = escaped(c);
        if used + size > budget {
            break;
        }
        used += size;
        n = offset + c.len_utf8();
    }
    format!("{}…", &s[..n])
}

/// `git diff` of a tree against an index, independent of the user's `diff.*`
/// settings that change what is listed or how it is written. Not pinned: the
/// prefixes and `core.quotePath` (names are read from `-z` listings only), and
/// `diff.algorithm`, `renameLimit`, `indentHeuristic` and the drivers' function
/// patterns, which are the user's taste and the same for every listing.
pub(crate) fn diff_args(flags: &[&str], base: &str) -> Vec<OsString> {
    let pinned = [
        "-c",
        "diff.suppressBlankEmpty=false",
        "diff",
        "--cached",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-relative",
        "--find-renames",
        "--submodule=short",
        "--ignore-submodules=none",
        "--inter-hunk-context=0",
        "-O/dev/null",
    ];
    args(&[&pinned, flags, &[base]].concat())
}

/// One record of a `--name-status -z` listing.
#[derive(Clone, Copy)]
pub(crate) struct Change<'a> {
    pub kind: u8,
    /// How alike the two files of a rename are, in percent.
    pub score: u8,
    /// Where a rename (or a copy) comes from.
    pub old: Option<&'a [u8]>,
    pub path: &'a [u8],
}
/// A record that the output limit cut is left out.
pub(crate) fn changes(listing: &[u8]) -> impl Iterator<Item = Change<'_>> {
    let end = listing.iter().rposition(|b| *b == 0).unwrap_or(0);
    let mut fields = listing[..end].split(|b| *b == 0);
    std::iter::from_fn(move || {
        let (kind, score) = fields.next()?.split_first()?;
        let first = fields.next()?;
        let (old, path) = match kind {
            b'R' | b'C' => (Some(first), fields.next()?),
            _ => (None, first),
        };
        let score = std::str::from_utf8(score).ok().and_then(|s| s.parse().ok());
        Some(Change {
            kind: *kind,
            score: score.unwrap_or(0),
            old,
            path,
        })
    })
}

/// What a file id stands for, by the working tree and what git tracks there.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileState {
    Present,
    /// A tracked file that is gone.
    Deleted,
    /// Gone too, but something else is found under its name: a folder, or a
    /// file seen through the symlink that replaced its folder.
    Replaced,
}
/// `mode`: what git tracks at exactly this path.
pub(crate) fn file_state(
    wt: &Path,
    path: &Path,
    mode: Option<&[u8]>,
) -> Result<FileState, GitError> {
    let examine = |path: &Path| match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => Ok(None),
        Err(e) => Err(GitError::Precondition(format!(
            "can't examine {}: {e}",
            path.display()
        ))),
    };
    if mode == Some(b"160000") {
        return Err(GitError::Invalid("gitlink is not a file".into()));
    }
    let mut parent = wt.to_path_buf();
    let mut in_folder = true;
    for part in path.parent().into_iter().flat_map(Path::components) {
        parent.push(part);
        in_folder = in_folder && examine(&parent)?.is_some_and(|m| m.is_dir());
    }
    let found = examine(&wt.join(path))?;
    let file = |m: &std::fs::Metadata| m.is_file() || m.is_symlink();
    if in_folder && found.as_ref().is_some_and(file) {
        return Ok(FileState::Present);
    }
    // A fifo or a device there is neither a file nor a deletion.
    if mode.is_none() || (in_folder && found.as_ref().is_some_and(|m| !m.is_dir())) {
        return Err(GitError::Invalid(
            "not a regular file, symlink or tracked deletion".into(),
        ));
    }
    Ok(match found {
        Some(_) => FileState::Replaced,
        None => FileState::Deleted,
    })
}

/// The mode and the path of an `ls-files --stage` or `ls-tree` entry.
pub(crate) fn mode_and_path(entry: &[u8]) -> Option<(&[u8], &[u8])> {
    let tab = entry.iter().position(|b| *b == b'\t')?;
    let space = entry.iter().position(|b| *b == b' ')?;
    Some((&entry[..space], &entry[tab + 1..]))
}

impl Git {
    pub(crate) async fn comparison_commit(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        scope: DiffScope,
        base: Option<&str>,
    ) -> Result<Option<String>, GitError> {
        match scope {
            DiffScope::Uncommitted => self.head(ctx, wt).await,
            DiffScope::SinceBase => {
                let base = self
                    .resolve_at(
                        ctx,
                        wt,
                        base.ok_or_else(|| GitError::Precondition("no base".into()))?,
                    )
                    .await?;
                self.optional(ctx, wt, &["merge-base", "HEAD", &base])
                    .await?
                    .map(Some)
                    .ok_or_else(|| GitError::Precondition("no merge-base".into()))
            }
        }
    }
    /// What the snapshot is compared with: the commit, or the empty tree.
    async fn comparison(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        from: Option<&str>,
        snapshot: &Snapshot,
    ) -> Result<String, GitError> {
        let base = match from {
            Some(commit) => commit.to_owned(),
            None => {
                let empty_tree = ["hash-object", "-t", "tree", "--stdin"];
                self.text(ctx, wt, &empty_tree).await?
            }
        };
        self.fetch_missing(ctx, wt, &base, snapshot).await?;
        Ok(base)
    }
    pub(crate) async fn conflicts(
        &self,
        ctx: &GitCtx,
        wt: &Path,
    ) -> Result<BTreeSet<Vec<u8>>, GitError> {
        let out = self
            .run(ctx, wt, &args(&["ls-files", "-u", "-z"]), false, None, &[])
            .await?;
        Ok(fields(&out.bytes)
            .filter_map(|entry| Some(mode_and_path(entry)?.1.to_vec()))
            .collect())
    }
    /// The mode tracked at exactly this path, in the index or else in `tree`.
    /// A folder has none.
    async fn tracked_mode(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        path: &Path,
        tree: Option<&str>,
    ) -> Result<Option<Vec<u8>>, GitError> {
        let mut questions = vec![args(&["ls-files", "--stage", "-z", "--"])];
        questions.extend(tree.map(|tree| args(&["ls-tree", "-z", tree, "--"])));
        for mut argv in questions {
            argv.push(path.into());
            let out = self.run(ctx, wt, &argv, false, None, &[]).await?;
            let mode = fields(&out.bytes)
                .filter_map(mode_and_path)
                .find(|(_, name)| *name == path.as_os_str().as_bytes())
                .map(|(mode, _)| mode.to_vec());
            if let Some(mode) = mode {
                return Ok((mode != b"040000").then_some(mode));
            }
        }
        Ok(None)
    }
    pub(crate) async fn diff_summary_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        scope: DiffScope,
        base: Option<&str>,
    ) -> Result<DiffSummary, GitError> {
        let from = self.comparison_commit(ctx, wt, scope, base).await?;
        let conflicts = self.conflicts(ctx, wt).await?;
        let snap = self.snapshot(ctx, wt).await?;
        let base = self.comparison(ctx, wt, from.as_deref(), &snap).await?;
        let argv = diff_args(&["--name-status", "-z"], &base);
        let names = self.run(ctx, wt, &argv, false, None, &snap.env).await?;
        let argv = diff_args(&["--numstat", "-z"], &base);
        let stats = self.run(ctx, wt, &argv, false, None, &snap.env).await?;
        let untracked: HashSet<_> = self
            .untracked(ctx, wt, &vec![])
            .await?
            .into_iter()
            .collect();
        // A repository inside this one is listed as `folder/`, and compared
        // as the link `folder`.
        let is_untracked = |kind, path: &[u8]| {
            untracked.contains(path) || (kind == b'A' && untracked.contains(&[path, b"/"].concat()))
        };

        let mut counts = HashMap::new();
        let mut records = stats.bytes.split(|b| *b == 0);
        while let Some(record) = records.next() {
            let mut columns = record.splitn(3, |b| *b == b'\t');
            let (Some(added), Some(removed), Some(path)) =
                (columns.next(), columns.next(), columns.next())
            else {
                continue;
            };
            let path = if path.is_empty() {
                // A rename: its two names follow.
                let _old = records.next();
                records.next().unwrap_or_default()
            } else {
                path
            };
            let count = |s: &[u8]| String::from_utf8_lossy(s).parse::<u32>().unwrap_or(0);
            counts.insert(path, (count(added), count(removed), added == b"-"));
        }
        // What the index still has isn't what the file has.
        for path in &snap.unavailable {
            counts.remove(path.as_slice());
        }

        let mut records: Vec<_> = changes(&names.bytes).collect();
        let mut seen: HashSet<_> = records.iter().map(|change| change.path).collect();
        for path in snap.unavailable.iter().chain(&conflicts) {
            if seen.insert(path) {
                records.push(Change {
                    kind: b'M',
                    score: 0,
                    old: None,
                    path,
                });
            }
        }
        let mut result = DiffSummary {
            scope,
            from_commit: from,
            files: vec![],
            omitted_files: 0,
            additions: 0,
            deletions: 0,
        };
        let mut size = 512;
        for Change {
            kind, old, path, ..
        } in records
        {
            let status = if conflicts.contains(path) {
                FileStatus::Conflicted
            } else if old.is_none() && is_untracked(kind, path) {
                FileStatus::Untracked
            } else {
                match kind {
                    b'A' => FileStatus::Added,
                    b'D' => FileStatus::Deleted,
                    b'R' | b'C' => FileStatus::Renamed,
                    b'T' => FileStatus::TypeChanged,
                    _ => FileStatus::Modified,
                }
            };
            let (additions, deletions, binary) = counts.get(path).copied().unwrap_or_default();
            result.additions = result.additions.saturating_add(additions);
            result.deletions = result.deletions.saturating_add(deletions);
            let long = |path: &[u8]| path.len() > MAX_PATH_BYTES;
            if long(path) || old.is_some_and(long) || result.files.len() >= MAX_DIFF_FILES {
                result.omitted_files = result.omitted_files.saturating_add(1);
                continue;
            }
            // The name of a deleted file can lead to another one by now.
            let metadata = (kind != b'D')
                .then(|| std::fs::symlink_metadata(wt.join(OsStr::from_bytes(path))).ok())
                .flatten();
            let file = DiffFile {
                id: id(path),
                path: String::from_utf8_lossy(path).into_owned(),
                old_id: old.map(id),
                old_path: old.map(|old| String::from_utf8_lossy(old).into_owned()),
                status,
                additions,
                deletions,
                binary,
                too_large: metadata
                    .as_ref()
                    .is_some_and(|m| m.len() > MAX_FILE_DIFF_BYTES as u64),
                symlink: metadata.is_some_and(|m| m.is_symlink()),
            };
            let n = serde_json::to_vec(&file).expect("serialize").len() + 1;
            if size + n > MAX_DIFF_SUMMARY_BYTES {
                result.omitted_files = result.omitted_files.saturating_add(1);
            } else {
                size += n;
                result.files.push(file);
            }
        }
        if names.overflow || stats.overflow {
            let argv = diff_args(&["--shortstat"], &base);
            let total = self.run(ctx, wt, &argv, false, None, &snap.env).await?;
            let count = String::from_utf8_lossy(&total.bytes)
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u32>().ok())
                .unwrap_or(0);
            result.omitted_files = count
                .saturating_sub(result.files.len() as u32)
                .max(result.omitted_files);
        }
        Ok(result)
    }
    pub(crate) async fn file_diff_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        scope: DiffScope,
        base: Option<&str>,
        path: &Path,
        context: DiffContext,
    ) -> Result<FileDiff, GitError> {
        let raw = path.as_os_str().as_bytes();
        let from = self.comparison_commit(ctx, wt, scope, base).await?;
        let mode = self.tracked_mode(ctx, wt, path, from.as_deref()).await?;
        file_state(wt, path, mode.as_deref())?;
        let mut result = FileDiff {
            id: id(raw),
            hunks: vec![],
            truncated: false,
            truncated_lines: 0,
        };
        if self.conflicts(ctx, wt).await?.contains(raw) {
            return Ok(result);
        }
        let snap = self.snapshot(ctx, wt).await?;
        if snap.unavailable.iter().any(|path| path == raw) {
            return Ok(result);
        }
        let base = self.comparison(ctx, wt, from.as_deref(), &snap).await?;
        let argv = diff_args(&["--name-status", "-z"], &base);
        let names = self.run(ctx, wt, &argv, false, None, &snap.env).await?;
        if names.overflow {
            return Err(GitError::Precondition("rename listing too large".into()));
        }
        let old = changes(&names.bytes)
            .find(|change| change.path == raw)
            .and_then(|change| change.old);
        let unified = match context {
            DiffContext::Lines { n } => format!("--unified={n}"),
            DiffContext::Full => "--unified=2147483647".into(),
        };
        let mut argv = diff_args(&[&unified], &base);
        argv.push("--".into());
        argv.push(exact_path(raw));
        argv.extend(old.map(exact_path));
        // `exact_path` needs pathspec magic, which is off for other reads.
        let mut env = snap.env.clone();
        env.push(("GIT_LITERAL_PATHSPECS".into(), "0".into()));
        let patch = self.run_patch(ctx, wt, &argv, &env).await?;
        result.hunks = patch.hunks;
        result.truncated = patch.omitted > 0;
        result.truncated_lines = patch.omitted.min(u32::MAX.into()) as u32;
        Ok(result)
    }
    pub(crate) async fn operation(
        &self,
        ctx: &GitCtx,
        wt: &Path,
    ) -> Result<Option<GitOperation>, GitError> {
        let gitdir = self
            .path(ctx, wt, &["rev-parse", "--absolute-git-dir"])
            .await?;
        for (name, op) in [
            ("MERGE_HEAD", GitOperation::Merge),
            ("rebase-merge", GitOperation::Rebase),
            ("rebase-apply", GitOperation::Rebase),
            ("CHERRY_PICK_HEAD", GitOperation::CherryPick),
            ("REVERT_HEAD", GitOperation::Revert),
            ("BISECT_LOG", GitOperation::Bisect),
        ] {
            // Whatever is there counts, also a link that leads nowhere, and only
            // `NotFound` says that nothing is.
            match std::fs::symlink_metadata(gitdir.join(name)) {
                Ok(_) => return Ok(Some(op)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(GitError::Spawn(error)),
            }
        }
        Ok(None)
    }
    pub(crate) async fn status_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        base: Option<&str>,
    ) -> Result<GitSummary, GitError> {
        let out = self
            .run(
                ctx,
                wt,
                &args(&[
                    "status",
                    "--porcelain=v2",
                    "--no-show-stash",
                    "-z",
                    "--untracked-files=all",
                    "--ignore-submodules=none",
                ]),
                false,
                None,
                &[],
            )
            .await?;
        let mut changed_files = 0u32;
        let mut untracked = 0;
        let mut conflicted = 0;
        let mut fields = out.bytes.split(|b| *b == 0);
        while let Some(f) = fields.next() {
            if f.len() < 3 || f.starts_with(b"#") {
                continue;
            }
            changed_files = changed_files.saturating_add(1);
            untracked += u32::from(f.starts_with(b"? "));
            conflicted += u32::from(f.starts_with(b"u "));
            if f.starts_with(b"2 ") {
                fields.next();
            }
        }
        let diff = self
            .diff_summary(ctx, wt, DiffScope::Uncommitted, None)
            .await?;
        let ahead_of_base = if let Some(base) = base {
            let base = self.resolve_at(ctx, wt, base).await?;
            self.optional(ctx, wt, &["rev-list", "--count", &format!("{base}..HEAD")])
                .await?
                .and_then(|s| s.parse().ok())
        } else {
            None
        };
        // A name over its cap is left out, and the counts with it (S14).
        let upstream = if let Some(name) = self
            .optional(
                ctx,
                wt,
                &[
                    "rev-parse",
                    "--abbrev-ref",
                    "--symbolic-full-name",
                    "@{upstream}",
                ],
            )
            .await?
            .filter(|name| name.len() <= MAX_REF_BYTES)
        {
            let counts = self
                .text(
                    ctx,
                    wt,
                    &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
                )
                .await?;
            let mut p = counts.split_whitespace();
            Some(UpstreamStatus {
                name,
                ahead: p.next().and_then(|s| s.parse().ok()).unwrap_or(0),
                behind: p.next().and_then(|s| s.parse().ok()).unwrap_or(0),
            })
        } else {
            None
        };
        Ok(GitSummary {
            changed_files,
            additions: diff.additions,
            deletions: diff.deletions,
            untracked,
            conflicted,
            ahead_of_base,
            upstream,
            operation: self.operation(ctx, wt).await?,
            overflow: out.overflow,
            computed_at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        })
    }
}
