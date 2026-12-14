use crate::{Git, GitCtx, GitError, runner::args};
use atrium_protocol::{git::*, limits::*};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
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
pub(crate) fn patch_path(raw: &[u8]) -> Vec<u8> {
    if !raw.starts_with(b"\"") {
        return raw.to_vec();
    }
    let mut out = Vec::new();
    let mut i = 1;
    while i + 1 < raw.len() {
        if raw[i] == b'\\' {
            i += 1;
            if raw[i].is_ascii_digit() && i + 2 < raw.len() {
                out.push((raw[i] - b'0') * 64 + (raw[i + 1] - b'0') * 8 + raw[i + 2] - b'0');
                i += 3;
                continue;
            }
            out.push(match raw[i] {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'b' => 8,
                b'f' => 12,
                b'v' => 11,
                b'a' => 7,
                c => c,
            });
        } else {
            out.push(raw[i]);
        }
        i += 1;
    }
    out
}
pub(crate) struct Snapshot {
    pub _dir: tempfile::TempDir,
    pub env: Vec<(OsString, OsString)>,
    pub unavailable: Vec<u8>,
}
impl Snapshot {
    fn unavailable_paths(&self) -> impl Iterator<Item = &[u8]> {
        self.unavailable
            .split(|b| *b == 0)
            .step_by(2)
            .filter(|path| !path.is_empty())
    }
}
impl Git {
    pub(crate) async fn snapshot(&self, ctx: &GitCtx, wt: &Path) -> Result<Snapshot, GitError> {
        self.snapshot_paths(ctx, wt, None).await
    }
    pub(crate) async fn snapshot_paths(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        selected: Option<&[std::path::PathBuf]>,
    ) -> Result<Snapshot, GitError> {
        let dir = tempfile::tempdir().map_err(GitError::Spawn)?;
        let mut env = vec![(
            "GIT_INDEX_FILE".into(),
            dir.path().join("index").into_os_string(),
        )];
        let mut objects = self
            .run(
                ctx,
                wt,
                &args(&[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "objects",
                ]),
                false,
                None,
                &[],
            )
            .await?
            .bytes;
        if objects.last() == Some(&b'\n') {
            objects.pop();
        }
        let mut alternate = vec![b'"'];
        for byte in objects {
            if (32..=126).contains(&byte) && byte != b'"' && byte != b'\\' {
                alternate.push(byte);
            } else {
                alternate.extend_from_slice(format!("\\{byte:03o}").as_bytes());
            }
        }
        alternate.push(b'"');
        std::fs::create_dir(dir.path().join("objects")).map_err(GitError::Spawn)?;
        env.push((
            "GIT_OBJECT_DIRECTORY".into(),
            dir.path().join("objects").into_os_string(),
        ));
        env.push((
            "GIT_ALTERNATE_OBJECT_DIRECTORIES".into(),
            OsString::from_vec(alternate),
        ));
        let location = self
            .run(
                ctx,
                wt,
                &args(&["rev-parse", "--path-format=absolute", "--git-path", "index"]),
                false,
                None,
                &[],
            )
            .await?;
        let mut bytes = location.bytes;
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        let location = std::path::PathBuf::from(OsString::from_vec(bytes));
        let destination = dir.path().join("index");
        let copy = tokio::task::spawn_blocking(move || -> Result<bool, GitError> {
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
                .open(location)
            {
                Ok(mut source) => {
                    let metadata = source.metadata().map_err(GitError::Spawn)?;
                    if !metadata.is_file() || metadata.len() > MAX_GIT_OUTPUT_BYTES as u64 {
                        return Err(GitError::Precondition(
                            "index is not a bounded regular file".into(),
                        ));
                    }
                    // Git treats cached entries whose mtime matches the index's
                    // timestamp as racy and rehashes them. A fresh copy timestamp
                    // can incorrectly make those entries look clean.
                    let modified = source
                        .metadata()
                        .and_then(|m| m.modified())
                        .map_err(GitError::Spawn)?;
                    let mut target = std::fs::File::create(destination).map_err(GitError::Spawn)?;
                    std::io::copy(
                        &mut std::io::Read::take(&mut source, MAX_GIT_OUTPUT_BYTES as u64 + 1),
                        &mut target,
                    )
                    .map_err(GitError::Spawn)?;
                    target.set_modified(modified).map_err(GitError::Spawn)?;
                    Ok(true)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(GitError::Spawn(e)),
            }
        });
        let copied = tokio::select! {
            result=copy=>result.map_err(|e|GitError::Unknown(e.to_string()))??,
            _=ctx.cancel.cancelled()=>return Err(GitError::Cancelled{cleaned:true}),
            _=tokio::time::sleep_until(ctx.deadline.into())=>return Err(GitError::Deadline),
        };
        if !copied {
            self.run(ctx, wt, &args(&["read-tree", "--empty"]), false, None, &env)
                .await?;
        }
        let mut unavailable = Vec::new();
        // Removal by index key works even below a path replaced by a symlink.
        let deleted = self
            .run(
                ctx,
                wt,
                &args(&["ls-files", "--deleted", "-z"]),
                false,
                None,
                &[],
            )
            .await?;
        if deleted.overflow {
            return Err(GitError::Precondition("deletions listing too large".into()));
        }
        if !deleted.bytes.is_empty() {
            self.run(
                ctx,
                wt,
                &args(&["update-index", "--force-remove", "-z", "--stdin"]),
                false,
                Some(deleted.bytes),
                &env,
            )
            .await?;
        }
        let mut pending = Vec::new();
        if let Some(selected) = selected {
            let paths: Vec<Vec<u8>> = selected
                .iter()
                .filter(|p| std::fs::symlink_metadata(wt.join(p)).is_ok())
                .map(|p| p.as_os_str().as_bytes().to_vec())
                .collect();
            if !paths.is_empty() {
                pending.push(paths);
            }
        } else {
            // --ignore-errors keeps good paths in the private index. Only fatal
            // errors need subdivision; an ordinary unreadable file is isolated
            // by metadata, rather than retrying every good file individually.
            match self
                .run(
                    ctx,
                    wt,
                    &args(&["add", "--ignore-errors", "-A", "--", "."]),
                    false,
                    None,
                    &env,
                )
                .await
            {
                Ok(_) => {}
                Err(GitError::Failed { .. }) => {
                    let paths = self
                        .run(
                            ctx,
                            wt,
                            &args(&[
                                "ls-files",
                                "--cached",
                                "--others",
                                "--exclude-standard",
                                "-z",
                            ]),
                            false,
                            None,
                            &[],
                        )
                        .await?;
                    if paths.overflow {
                        return Err(GitError::Precondition("snapshot listing too large".into()));
                    }
                    pending.push(
                        paths
                            .bytes
                            .split(|b| *b == 0)
                            .filter(|p| !p.is_empty())
                            .map(|p| p.to_vec())
                            .collect(),
                    );
                }
                Err(e) => return Err(e),
            }
        }
        while let Some(paths) = pending.pop() {
            if paths.is_empty() {
                continue;
            }
            let mut input = Vec::new();
            for path in &paths {
                input.extend_from_slice(path);
                input.push(0);
            }
            match self
                .run(
                    ctx,
                    wt,
                    &args(&[
                        "add",
                        "--ignore-errors",
                        "-A",
                        "--pathspec-from-file=-",
                        "--pathspec-file-nul",
                    ]),
                    false,
                    Some(input),
                    &env,
                )
                .await
            {
                Ok(_) => {}
                Err(GitError::Failed { .. }) if selected.is_none() && paths.len() > 1 => {
                    let half = paths.len() / 2;
                    pending.push(paths[..half].to_vec());
                    pending.push(paths[half..].to_vec());
                }
                Err(GitError::Failed { .. }) if selected.is_none() => {
                    use std::os::unix::fs::MetadataExt;
                    let path = &paths[0];
                    unavailable.extend_from_slice(path);
                    unavailable.push(0);
                    match std::fs::symlink_metadata(wt.join(OsString::from_vec(path.clone()))) {
                        Ok(m) => unavailable.extend_from_slice(
                            format!(
                                "{}:{}:{}:{}:{}:{}",
                                m.mode(),
                                m.len(),
                                m.mtime(),
                                m.mtime_nsec(),
                                m.ctime(),
                                m.ctime_nsec()
                            )
                            .as_bytes(),
                        ),
                        Err(e) => {
                            unavailable.extend_from_slice(format!("{:?}", e.kind()).as_bytes())
                        }
                    }
                    unavailable.push(0);
                }
                Err(e) => return Err(e),
            }
        }
        Ok(Snapshot {
            _dir: dir,
            env,
            unavailable,
        })
    }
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
    pub(crate) async fn diff_args(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        from: Option<&str>,
        flag: &str,
        env: &[(OsString, OsString)],
    ) -> Result<Vec<OsString>, GitError> {
        let base = match from {
            Some(s) => s.to_owned(),
            None => {
                self.text(ctx, wt, &["hash-object", "-t", "tree", "--stdin"])
                    .await?
            }
        };
        if self
            .optional(
                ctx,
                wt,
                &["config", "--get-regexp", "remote\\..*\\.promisor"],
            )
            .await?
            .is_some()
        {
            // Run the content-reading part once with the real store primary
            // and our new blobs as an alternate. Git batches the lazy fetches
            // it needs; only fetched objects are written to the repository.
            // The private index stays private and diff writes no new blobs.
            let mut prefetch_env: Vec<_> = env
                .iter()
                .filter(|(key, _)| key == "GIT_INDEX_FILE")
                .cloned()
                .collect();
            if let Some((_, objects)) = env.iter().find(|(key, _)| key == "GIT_OBJECT_DIRECTORY") {
                let mut quoted = vec![b'"'];
                for byte in objects.as_bytes() {
                    if (32..=126).contains(byte) && *byte != b'"' && *byte != b'\\' {
                        quoted.push(*byte);
                    } else {
                        quoted.extend_from_slice(format!("\\{byte:03o}").as_bytes());
                    }
                }
                quoted.push(b'"');
                prefetch_env.push((
                    "GIT_ALTERNATE_OBJECT_DIRECTORIES".into(),
                    OsString::from_vec(quoted),
                ));
            }
            self.run(
                ctx,
                wt,
                &args(&[
                    "diff",
                    "--cached",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--find-renames",
                    "--numstat",
                    &base,
                ]),
                false,
                None,
                &prefetch_env,
            )
            .await?;
        }
        Ok(args(&[
            "-c",
            "diff.suppressBlankEmpty=false",
            "diff",
            "--no-color",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--find-renames",
            flag,
            &base,
        ]))
    }
    pub(crate) async fn conflicts(
        &self,
        ctx: &GitCtx,
        wt: &Path,
    ) -> Result<HashSet<Vec<u8>>, GitError> {
        let out = self
            .run(ctx, wt, &args(&["ls-files", "-u", "-z"]), false, None, &[])
            .await?;
        Ok(out
            .bytes
            .split(|b| *b == 0)
            .filter_map(|r| {
                r.iter()
                    .position(|b| *b == b'\t')
                    .map(|n| r[n + 1..].to_vec())
            })
            .collect())
    }
    pub(crate) async fn validate_files(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        paths: &[std::path::PathBuf],
    ) -> Result<HashSet<Vec<u8>>, GitError> {
        let index = self
            .run(
                ctx,
                wt,
                &args(&["ls-files", "--stage", "-z"]),
                false,
                None,
                &[],
            )
            .await?;
        if index.overflow {
            return Err(GitError::Precondition("index listing too large".into()));
        }
        let tree = match self
            .run(
                ctx,
                wt,
                &args(&["ls-tree", "-r", "-z", "HEAD"]),
                false,
                None,
                &[],
            )
            .await
        {
            Ok(out) => out,
            Err(GitError::Failed { .. }) => crate::runner::Output {
                bytes: vec![],
                overflow: false,
                patch_lines: 0,
            },
            Err(e) => return Err(e),
        };
        if tree.overflow {
            return Err(GitError::Precondition("tree listing too large".into()));
        }
        let mut tracked = HashMap::new();
        let mut indexed = HashSet::new();
        for (listing, is_index) in [(&tree.bytes, false), (&index.bytes, true)] {
            for entry in listing.split(|b| *b == 0) {
                if let Some(tab) = entry.iter().position(|b| *b == b'\t') {
                    let name = entry[tab + 1..].to_vec();
                    if is_index {
                        indexed.insert(name.clone());
                    }
                    tracked.insert(name, entry.starts_with(b"160000 "));
                }
            }
        }
        let wt = wt.to_owned();
        let paths = paths.to_vec();
        let job = tokio::task::spawn_blocking(move || {
            for path in paths {
                let raw = path.as_os_str().as_bytes();
                if tracked.get(raw) == Some(&true) {
                    return Err(GitError::Invalid("gitlink is not a file".into()));
                }
                let mut parent = wt.clone();
                let mut blocked = false;
                for part in path
                    .components()
                    .take(path.components().count().saturating_sub(1))
                {
                    parent.push(part);
                    match std::fs::symlink_metadata(&parent) {
                        Ok(m) if !m.is_dir() => {
                            blocked = true;
                            break;
                        }
                        Ok(_) => (),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            blocked = true;
                            break;
                        }
                        Err(e) => return Err(GitError::Spawn(e)),
                    }
                }
                if blocked {
                    if tracked.contains_key(raw) {
                        continue;
                    }
                    return Err(GitError::Invalid("unsafe file ancestor".into()));
                }
                match std::fs::symlink_metadata(wt.join(&path)) {
                    Ok(m) if m.is_file() || m.file_type().is_symlink() => (),
                    Err(e)
                        if e.kind() == std::io::ErrorKind::NotFound
                            && tracked.contains_key(raw) => {}
                    _ => {
                        return Err(GitError::Invalid(
                            "not a regular file, symlink or tracked deletion".into(),
                        ));
                    }
                }
            }
            Ok(indexed)
        });
        tokio::select! {
            result=job=>result.map_err(|e|GitError::Unknown(e.to_string()))?,
            _=ctx.cancel.cancelled()=>Err(GitError::Cancelled{cleaned:true}),
            _=tokio::time::sleep_until(ctx.deadline.into())=>Err(GitError::Deadline),
        }
    }
    async fn validate_file_at(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        path: &Path,
        tree: Option<&str>,
    ) -> Result<(), GitError> {
        let mut parent = wt.to_path_buf();
        let mut blocked = false;
        let parts: Vec<_> = path.components().collect();
        for part in &parts[..parts.len().saturating_sub(1)] {
            parent.push(part);
            let meta = match std::fs::symlink_metadata(&parent) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(GitError::Spawn(e)),
            };
            if !meta.is_dir() || meta.file_type().is_symlink() {
                blocked = true;
                break;
            }
        }
        let mut argv = args(&["ls-files", "--stage", "-z", "--"]);
        argv.push(path.into());
        let mut tracked = self.run(ctx, wt, &argv, false, None, &[]).await?;
        if tracked.bytes.is_empty()
            && let Some(tree) = tree
        {
            let mut argv = args(&["ls-tree", "-z", tree, "--"]);
            argv.push(path.into());
            match self.run(ctx, wt, &argv, false, None, &[]).await {
                Ok(out) => tracked = out,
                Err(GitError::Failed { .. }) => (),
                Err(e) => return Err(e),
            }
        }
        tracked.bytes = tracked
            .bytes
            .split(|b| *b == 0)
            .filter(|entry| {
                entry
                    .iter()
                    .position(|b| *b == b'\t')
                    .is_some_and(|tab| &entry[tab + 1..] == path.as_os_str().as_bytes())
            })
            .flat_map(|entry| entry.iter().copied().chain([0]))
            .collect();
        if tracked.bytes.starts_with(b"160000 ") {
            return Err(GitError::Invalid("gitlink is not a file".into()));
        }
        if blocked {
            return if tracked.bytes.is_empty() {
                Err(GitError::Invalid("unsafe file ancestor".into()))
            } else {
                Ok(())
            };
        }
        match std::fs::symlink_metadata(wt.join(path)) {
            Ok(m) if m.is_file() || m.file_type().is_symlink() => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !tracked.bytes.is_empty() => {
                Ok(())
            }
            _ => Err(GitError::Invalid(
                "not a regular file, symlink or tracked deletion".into(),
            )),
        }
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
        let mut argv = self
            .diff_args(ctx, wt, from.as_deref(), "--name-status", &snap.env)
            .await?;
        argv.push("-z".into());
        let mut names = self.run(ctx, wt, &argv, false, None, &snap.env).await?;
        let mut missing = snap.unavailable.split(|b| *b == 0);
        while let Some(path) = missing.next() {
            missing.next();
            if !path.is_empty() && !names.bytes.split(|b| *b == 0).any(|p| p == path) {
                names.bytes.extend_from_slice(b"M\0");
                names.bytes.extend_from_slice(path);
                names.bytes.push(0);
            }
        }
        let mut argv = self
            .diff_args(ctx, wt, from.as_deref(), "--numstat", &snap.env)
            .await?;
        argv.push("-z".into());
        let stats = self.run(ctx, wt, &argv, false, None, &snap.env).await?;
        let untracked = self
            .run(
                ctx,
                wt,
                &args(&["ls-files", "--others", "--exclude-standard", "-z"]),
                false,
                None,
                &[],
            )
            .await?;
        let untracked: HashSet<_> = untracked.bytes.split(|b| *b == 0).map(Vec::from).collect();
        let mut counts = HashMap::new();
        let mut fields = stats.bytes.split(|b| *b == 0);
        while let Some(field) = fields.next() {
            if field.is_empty() {
                continue;
            }
            let mut columns = field.splitn(3, |b| *b == b'\t');
            let a = columns.next().unwrap_or_default();
            let d = columns.next().unwrap_or_default();
            let path = columns.next().unwrap_or_default();
            let path = if path.is_empty() {
                let _old = fields.next();
                fields.next().unwrap_or_default()
            } else {
                path
            };
            let parse = |s: &[u8]| String::from_utf8_lossy(s).parse::<u32>().unwrap_or(0);
            counts.insert(path.to_vec(), (parse(a), parse(d), a == b"-"));
        }
        let mut result = DiffSummary {
            scope,
            from_commit: from,
            files: vec![],
            omitted_files: 0,
            additions: 0,
            deletions: 0,
        };
        for path in snap.unavailable_paths() {
            counts.remove(path);
        }
        let complete = names
            .bytes
            .iter()
            .rposition(|b| *b == 0)
            .map_or(0, |n| n + 1);
        let mut fields = names.bytes[..complete].split(|b| *b == 0);
        let mut seen = HashSet::new();
        let mut size = 512;
        while let Some(kind) = fields.next() {
            if kind.is_empty() {
                continue;
            }
            let Some(old) = fields.next() else {
                break;
            };
            let rename = kind.starts_with(b"R") || kind.starts_with(b"C");
            let path = if rename {
                let Some(path) = fields.next() else {
                    break;
                };
                path
            } else {
                old
            };
            seen.insert(path.to_vec());
            let status = if conflicts.contains(path) {
                FileStatus::Conflicted
            } else if !rename && untracked.contains(path) {
                FileStatus::Untracked
            } else {
                match kind[0] {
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
            if path.len() > MAX_PATH_BYTES || old.len() > MAX_PATH_BYTES {
                result.omitted_files = result.omitted_files.saturating_add(1);
                continue;
            }
            let file = DiffFile {
                id: id(path),
                path: String::from_utf8_lossy(path).into_owned(),
                old_id: rename.then(|| id(old)),
                old_path: rename.then(|| String::from_utf8_lossy(old).into_owned()),
                status,
                additions,
                deletions,
                binary,
                too_large: std::fs::symlink_metadata(wt.join(OsString::from_vec(path.to_vec())))
                    .is_ok_and(|m| m.len() > MAX_FILE_DIFF_BYTES as u64),
                symlink: std::fs::symlink_metadata(wt.join(OsString::from_vec(path.to_vec())))
                    .is_ok_and(|m| m.file_type().is_symlink()),
            };
            let n = serde_json::to_vec(&file).expect("serialize").len() + 1;
            if path.len() > MAX_PATH_BYTES
                || old.len() > MAX_PATH_BYTES
                || result.files.len() >= MAX_DIFF_FILES
                || size + n > MAX_DIFF_SUMMARY_BYTES
            {
                result.omitted_files = result.omitted_files.saturating_add(1);
            } else {
                size += n;
                result.files.push(file);
            }
        }
        for path in conflicts.difference(&seen) {
            let file = DiffFile {
                id: id(path),
                path: String::from_utf8_lossy(path).into_owned(),
                old_id: None,
                old_path: None,
                status: FileStatus::Conflicted,
                additions: 0,
                deletions: 0,
                binary: false,
                too_large: false,
                symlink: false,
            };
            let n = serde_json::to_vec(&file).expect("serialize").len() + 1;
            if path.len() > MAX_PATH_BYTES
                || result.files.len() >= MAX_DIFF_FILES
                || size + n > MAX_DIFF_SUMMARY_BYTES
            {
                result.omitted_files = result.omitted_files.saturating_add(1);
            } else {
                size += n;
                result.files.push(file);
            }
        }
        if names.overflow || stats.overflow {
            let argv = self
                .diff_args(
                    ctx,
                    wt,
                    result.from_commit.as_deref(),
                    "--shortstat",
                    &snap.env,
                )
                .await?;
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
        let from = self.comparison_commit(ctx, wt, scope, base).await?;
        self.validate_file_at(ctx, wt, path, from.as_deref())
            .await?;
        let mut result = FileDiff {
            id: id(path.as_os_str().as_bytes()),
            hunks: vec![],
            truncated: false,
            truncated_lines: 0,
        };
        if self
            .conflicts(ctx, wt)
            .await?
            .contains(path.as_os_str().as_bytes())
        {
            return Ok(result);
        }
        let snap = self.snapshot(ctx, wt).await?;
        if snap
            .unavailable_paths()
            .any(|raw| raw == path.as_os_str().as_bytes())
        {
            return Ok(result);
        }
        let flag = match context {
            DiffContext::Lines { n } => format!("--unified={n}"),
            DiffContext::Full => "--unified=2147483647".into(),
        };
        let mut argv = self
            .diff_args(ctx, wt, from.as_deref(), &flag, &snap.env)
            .await?;
        argv.push("--".into());
        argv.push(path.into());
        let mut listing = self
            .diff_args(ctx, wt, from.as_deref(), "--name-status", &snap.env)
            .await?;
        listing.push("-z".into());
        let names = self.run(ctx, wt, &listing, false, None, &snap.env).await?;
        if names.overflow {
            return Err(GitError::Precondition("rename listing too large".into()));
        }
        let mut fields = names.bytes.split(|b| *b == 0);
        while let Some(kind) = fields.next() {
            if kind.is_empty() {
                continue;
            }
            let old = fields.next().unwrap_or_default();
            if kind.starts_with(b"R") || kind.starts_with(b"C") {
                let new = fields.next().unwrap_or_default();
                if new == path.as_os_str().as_bytes() {
                    argv.push(OsString::from_vec(old.to_vec()));
                }
            }
        }
        let mut out = self.run(ctx, wt, &argv, false, None, &snap.env).await?;
        result.truncated = out.overflow;
        if out.overflow {
            let complete = out
                .bytes
                .iter()
                .rposition(|b| *b == b'\n')
                .map_or(0, |n| n + 1);
            out.bytes.truncate(complete);
        }
        let mut size = serde_json::to_vec(&result).expect("serialize").len() + 32;
        let mut raw = 0;
        let mut accepting = true;
        let mut old_no = 0;
        let mut new_no = 0;
        let mut in_hunk = false;
        let mut section = false;
        let mut old_path = Vec::new();
        for line in out.bytes.split(|b| *b == b'\n') {
            if let Some(raw) = line.strip_prefix(b"--- ") {
                old_path = patch_path(raw);
                continue;
            }
            if let Some(raw) = line.strip_prefix(b"+++ ") {
                let new_path = patch_path(raw);
                let name = if new_path == b"/dev/null" {
                    old_path.get(2..).unwrap_or_default()
                } else {
                    new_path.get(2..).unwrap_or_default()
                };
                section = name == path.as_os_str().as_bytes();
                continue;
            }
            if line.starts_with(b"diff ") {
                section = false;
                in_hunk = false;
                continue;
            }
            if !section {
                continue;
            }
            if line.starts_with(b"@@ ") {
                in_hunk = true;
                let text = String::from_utf8_lossy(line);
                let mut parts = text.split_whitespace();
                parts.next();
                let range = |s: &str| {
                    let mut p = s[1..].split(',');
                    (
                        p.next().unwrap_or("0").parse::<u32>().unwrap_or(0),
                        p.next().unwrap_or("1").parse::<u32>().unwrap_or(0),
                    )
                };
                let (os, ol) = range(parts.next().unwrap_or("-0"));
                let (ns, nl) = range(parts.next().unwrap_or("+0"));
                old_no = os;
                new_no = ns;
                let h = Hunk {
                    old_start: os,
                    old_lines: ol,
                    new_start: ns,
                    new_lines: nl,
                    header: cut(&text, MAX_TEXT_BYTES),
                    lines: vec![],
                };
                let n = serde_json::to_vec(&h).expect("serialize").len() + 1;
                if !accepting
                    || size + n > MAX_FILE_DIFF_RESPONSE_BYTES
                    || raw > MAX_FILE_DIFF_BYTES
                {
                    accepting = false;
                    result.truncated = true;
                    continue;
                }
                size += n;
                result.hunks.push(h);
                continue;
            }
            if !in_hunk || result.hunks.is_empty() || line.is_empty() {
                continue;
            }
            let (kind, old, new) = match line[0] {
                b'+' => {
                    let n = new_no;
                    new_no += 1;
                    (LineKind::Added, None, Some(n))
                }
                b'-' => {
                    let n = old_no;
                    old_no += 1;
                    (LineKind::Removed, Some(n), None)
                }
                b' ' => {
                    let o = old_no;
                    let n = new_no;
                    old_no += 1;
                    new_no += 1;
                    (LineKind::Context, Some(o), Some(n))
                }
                b'\\' => (LineKind::NoNewlineMarker, None, None),
                _ => continue,
            };
            raw += line.len() + 1;
            let text = String::from_utf8_lossy(&line[1..]);
            let rendered = cut(&text, MAX_DIFF_LINE_BYTES);
            let cut_line = rendered != text;
            let item = DiffLine {
                kind,
                old_no: old,
                new_no: new,
                text: rendered,
                cut: cut_line,
            };
            let n = serde_json::to_vec(&item).expect("serialize").len() + 1;
            if !accepting || raw > MAX_FILE_DIFF_BYTES || size + n > MAX_FILE_DIFF_RESPONSE_BYTES {
                accepting = false;
                result.truncated = true;
                result.truncated_lines = result.truncated_lines.saturating_add(1);
            } else {
                size += n;
                result.hunks.last_mut().expect("hunk").lines.push(item);
            }
        }
        let returned = result
            .hunks
            .iter()
            .map(|h| h.lines.len() as u64)
            .sum::<u64>();
        result.truncated_lines = out
            .patch_lines
            .saturating_sub(returned)
            .min(u32::MAX as u64) as u32;
        Ok(result)
    }
    pub(crate) async fn operation(
        &self,
        ctx: &GitCtx,
        wt: &Path,
    ) -> Result<Option<GitOperation>, GitError> {
        let gitdir = self
            .text(ctx, wt, &["rev-parse", "--absolute-git-dir"])
            .await?;
        for (name, op) in [
            ("MERGE_HEAD", GitOperation::Merge),
            ("rebase-merge", GitOperation::Rebase),
            ("rebase-apply", GitOperation::Rebase),
            ("CHERRY_PICK_HEAD", GitOperation::CherryPick),
            ("REVERT_HEAD", GitOperation::Revert),
            ("BISECT_LOG", GitOperation::Bisect),
        ] {
            if Path::new(&gitdir).join(name).exists() {
                return Ok(Some(op));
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
