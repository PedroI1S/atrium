//! The working tree as git would stage it, in an index and an object folder of
//! its own: reads compare it, and the user's index and objects stay as they are.

use crate::{Git, GitCtx, GitError, changes::changes, runner::args};
use atrium_protocol::limits::MAX_GIT_OUTPUT_BYTES;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    ffi::{OsStr, OsString},
    io::Read,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

type Env = Vec<(OsString, OsString)>;

/// Maximum fatal-error retry attempts per attribute group before returning an
/// explicit error rather than silently discarding untried files.
const FATAL_BUDGET: usize = 64;

/// Maximum false stderr hints tolerated per attribute group before disabling
/// hint prioritization and relying purely on bisection for that group.
const MAX_FALSE_HINTS: usize = 2;

pub(crate) struct Snapshot {
    dir: tempfile::TempDir,
    /// Makes a command use the snapshot's index and objects.
    pub env: Env,
    /// Changed files that git couldn't read.
    pub unavailable: Vec<Vec<u8>>,
}

/// `core.splitIndex` would leave a shared index in the repository at every
/// read, and `core.safecrlf` can refuse content that is only compared here.
fn with_config(files: &Env, disabled: &[OsString]) -> Env {
    let pinned = ["core.splitIndex".into(), "core.safecrlf".into()];
    let mut env = files.clone();
    let count = pinned.len() + disabled.len();
    env.push(("GIT_CONFIG_COUNT".into(), count.to_string().into()));
    for (n, key) in pinned.iter().chain(disabled).enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{n}").into(), key.clone()));
        env.push((format!("GIT_CONFIG_VALUE_{n}").into(), "false".into()));
    }
    env
}

/// One path in `GIT_ALTERNATE_OBJECT_DIRECTORIES`, quoted as git reads it.
fn alternate(path: &Path) -> OsString {
    let mut quoted = vec![b'"'];
    for byte in path.as_os_str().as_bytes() {
        if matches!(byte, b' '..=b'~') && !matches!(byte, b'"' | b'\\') {
            quoted.push(*byte);
        } else {
            quoted.extend_from_slice(format!("\\{byte:03o}").as_bytes());
        }
    }
    quoted.push(b'"');
    OsString::from_vec(quoted)
}

/// The fields of a `-z` listing.
pub(crate) fn fields(listing: &[u8]) -> impl Iterator<Item = &[u8]> {
    listing.split(|b| *b == 0).filter(|field| !field.is_empty())
}

pub(crate) fn nul_terminated<'a>(paths: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
    let mut list = Vec::new();
    for path in paths {
        list.extend_from_slice(path);
        list.push(0);
    }
    list
}

/// Copies the index. Git takes an entry that is as new as its index for racy,
/// and reads the file again: a copy with a newer time would hide a change.
fn copy_index(from: &Path, to: &Path) -> Result<bool, GitError> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut source = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(from)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(GitError::Spawn(e)),
    };
    let metadata = source.metadata().map_err(GitError::Spawn)?;
    if !metadata.is_file() || metadata.len() > MAX_GIT_OUTPUT_BYTES as u64 {
        return Err(GitError::Precondition(
            "index is not a bounded regular file".into(),
        ));
    }
    let mut copy = || {
        let mut target = std::fs::File::create(to)?;
        let copied = std::io::copy(
            &mut Read::take(&mut source, MAX_GIT_OUTPUT_BYTES as u64 + 1),
            &mut target,
        )?;
        target.set_modified(metadata.modified()?)?;
        Ok(copied)
    };
    let copied = copy().map_err(GitError::Spawn)?;
    if copied > MAX_GIT_OUTPUT_BYTES as u64 {
        return Err(GitError::Precondition(
            "index is not a bounded regular file".into(),
        ));
    }
    Ok(true)
}

impl Snapshot {
    /// Where another index can be made.
    pub(crate) fn second_index(&self) -> OsString {
        self.dir.path().join("second-index").into()
    }
}

impl Git {
    /// Runs blocking file access under the deadline and the cancel token.
    pub(crate) async fn blocking<T: Send + 'static>(
        &self,
        ctx: &GitCtx,
        work: impl FnOnce() -> Result<T, GitError> + Send + 'static,
    ) -> Result<T, GitError> {
        tokio::select! {
            result = tokio::task::spawn_blocking(work) => result.map_err(|e| GitError::Unknown(e.to_string()))?,
            _ = ctx.cancel.cancelled() => Err(GitError::Cancelled { cleaned: true }),
            _ = tokio::time::sleep_until(ctx.deadline.into()) => Err(GitError::Deadline),
        }
    }

    /// A listing whose end matters.
    pub(crate) async fn listing(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        argv: &[&str],
        input: Option<Vec<u8>>,
        env: &Env,
    ) -> Result<Vec<u8>, GitError> {
        let out = self.run(ctx, wt, &args(argv), false, input, env).await?;
        if out.overflow {
            return Err(GitError::Precondition(format!(
                "git {} listing too large",
                argv[0]
            )));
        }
        Ok(out.bytes)
    }

    /// The whole working tree.
    pub(crate) async fn snapshot(&self, ctx: &GitCtx, wt: &Path) -> Result<Snapshot, GitError> {
        let (dir, files) = self.private_index(ctx, wt).await?;
        let env = with_config(&files, &[]);
        let mut unavailable = Vec::new();
        // Git decides what is deleted, unreadable or ignored. With
        // `--ignore-errors` an ordinary failure (1) leaves out only its files.
        let argv = args(&["add", "--ignore-errors", "--sparse", "-A"]);
        match self.run(ctx, wt, &argv, false, None, &env).await {
            Ok(_) => (),
            Err(GitError::Failed { code, .. }) => {
                let required = self.required_filters(ctx, wt).await?;
                let lenient = with_config(&files, &required);
                if code != Some(1) {
                    self.add_in_parts(ctx, wt, &env, &lenient, &required)
                        .await?;
                }
                // What still differs from the index is what couldn't be read.
                (_, unavailable) = self.tracked_changes(ctx, wt, &lenient).await?;
                unavailable.extend(self.untracked(ctx, wt, &lenient).await?);
            }
            Err(e) => return Err(e),
        }
        Ok(Snapshot {
            dir,
            env,
            unavailable,
        })
    }

    /// Every deletion, and of the rest only these files (S5, CR-37).
    pub(crate) async fn selected_snapshot(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        present: &[&[u8]],
    ) -> Result<Snapshot, GitError> {
        let (dir, files) = self.private_index(ctx, wt).await?;
        let required = self.required_filters(ctx, wt).await?;
        let lenient = with_config(&files, &required);
        let env = with_config(&files, &[]);
        let (deleted, _) = self.tracked_changes(ctx, wt, &lenient).await?;
        self.unstage(ctx, wt, deleted.iter().map(Vec::as_slice), &lenient)
            .await?;
        if !present.is_empty() {
            self.add(ctx, wt, present.iter().copied(), &env).await?;
        }
        Ok(Snapshot {
            dir,
            env,
            unavailable: vec![],
        })
    }

    async fn private_index(
        &self,
        ctx: &GitCtx,
        wt: &Path,
    ) -> Result<(tempfile::TempDir, Env), GitError> {
        // Git opens what is in it by path until the last command, so it can't
        // go earlier, and a killed daemon leaves it. The name says whose it is.
        let dir = tempfile::Builder::new()
            .prefix("atrium-git-")
            .tempdir()
            .map_err(GitError::Spawn)?;
        let index = dir.path().join("index");
        let objects = dir.path().join("objects");
        std::fs::create_dir(&objects).map_err(GitError::Spawn)?;
        let real_objects = self.git_path(ctx, wt, "objects").await?;
        let files = vec![
            ("GIT_INDEX_FILE".into(), index.clone().into()),
            ("GIT_OBJECT_DIRECTORY".into(), objects.into()),
            (
                "GIT_ALTERNATE_OBJECT_DIRECTORIES".into(),
                alternate(&real_objects),
            ),
        ];
        let real_index = self.git_path(ctx, wt, "index").await?;
        // The copy goes on after a cancel. It holds the folder, which would
        // otherwise be removed while a file is still being made in it.
        let (dir, copied) = self
            .blocking(ctx, move || {
                let copied = copy_index(&real_index, &index)?;
                Ok((dir, copied))
            })
            .await?;
        if !copied {
            let argv = args(&["read-tree", "--empty"]);
            let env = with_config(&files, &[]);
            self.run(ctx, wt, &argv, false, None, &env).await?;
        }
        Ok((dir, files))
    }

    /// The configuration keys of filters whose failure is fatal to git.
    async fn required_filters(&self, ctx: &GitCtx, wt: &Path) -> Result<Vec<OsString>, GitError> {
        let pattern = r"^filter\..*\.required$";
        let argv = ["-z", "--name-only", "--get-regexp", pattern];
        let keys = self.config_list(ctx, wt, &argv).await?;
        Ok(fields(&keys)
            .map(|key| OsString::from_vec(key.to_vec()))
            .collect())
    }

    /// Tracked files that differ from the index: the deleted ones, as git
    /// decides it (a file it may not examine isn't one), and the others.
    /// `lenient`, as comparing a file can run its filter.
    async fn tracked_changes(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        lenient: &Env,
    ) -> Result<(Vec<Vec<u8>>, Vec<Vec<u8>>), GitError> {
        let argv = [
            "diff-files",
            "--ignore-submodules=dirty",
            "--name-status",
            "-z",
        ];
        let listing = self.listing(ctx, wt, &argv, None, lenient).await?;
        let mut deleted = Vec::new();
        let mut present = Vec::new();
        for change in changes(&listing) {
            if change.kind == b'D' {
                deleted.push(change.path.to_vec());
            } else if present.last().is_none_or(|last| last != change.path) {
                present.push(change.path.to_vec());
            }
        }
        // A conflicted file that was removed is listed twice.
        let gone: HashSet<_> = deleted.iter().collect();
        present.retain(|path| !gone.contains(path));
        Ok((deleted, present))
    }

    pub(crate) async fn untracked(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        env: &Env,
    ) -> Result<Vec<Vec<u8>>, GitError> {
        let argv = ["ls-files", "--others", "--exclude-standard", "-z"];
        let listing = self.listing(ctx, wt, &argv, None, env).await?;
        Ok(fields(&listing).map(<[u8]>::to_vec).collect())
    }

    /// Removal by name also works below a path that became a symlink.
    async fn unstage(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        paths: impl IntoIterator<Item = &[u8]>,
        env: &Env,
    ) -> Result<(), GitError> {
        let input = nul_terminated(paths);
        if !input.is_empty() {
            let argv = args(&["update-index", "--force-remove", "-z", "--stdin"]);
            self.run(ctx, wt, &argv, false, Some(input), env).await?;
        }
        Ok(())
    }

    async fn add(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        paths: impl IntoIterator<Item = &[u8]>,
        env: &Env,
    ) -> Result<(), GitError> {
        let argv = args(&[
            "add",
            "--ignore-errors",
            "--sparse",
            "-A",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]);
        let input = nul_terminated(paths);
        self.run(ctx, wt, &argv, false, Some(input), env).await?;
        Ok(())
    }

    /// A fatal error leaves out every file, and doesn't say whose it is. The
    /// files that can cause one are told by their attributes; a kind that
    /// fails is halved until its bad files are alone.
    async fn add_in_parts(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        env: &Env,
        lenient: &Env,
        required: &[OsString],
    ) -> Result<(), GitError> {
        let (deleted, mut changed) = self.tracked_changes(ctx, wt, lenient).await?;
        changed.extend(self.untracked(ctx, wt, lenient).await?);
        self.unstage(ctx, wt, deleted.iter().map(Vec::as_slice), lenient)
            .await?;
        let argv = [
            "check-attr",
            "-z",
            "--stdin",
            "filter",
            "working-tree-encoding",
        ];
        let input = nul_terminated(changed.iter().map(Vec::as_slice));
        let attributes = self.listing(ctx, wt, &argv, Some(input), lenient).await?;
        // Each file has two records of three fields: path, attribute, value.
        let attributes: Vec<_> = attributes.split(|b| *b == 0).collect();
        let mut kinds = BTreeMap::<_, Vec<&[u8]>>::new();
        for [path, _, filter, _, _, encoding] in attributes.as_chunks().0 {
            let (filter, encoding): (&[u8], &[u8]) = (filter, encoding);
            let key = [b"filter.", filter, b".required"].concat();
            let filtered = required.iter().any(|name| name.as_bytes() == key);
            let filter = if filtered { filter } else { b"" };
            kinds
                .entry((filtered, filter, encoding))
                .or_default()
                .push(path);
        }
        let mut attempts = 0usize;
        let mut exec_path: Option<Option<OsString>> = None;
        let mut missing_filters: HashMap<&[u8], bool> = HashMap::new();
        for ((filtered, filter, _), paths) in kinds {
            // Writing the index can read files of another kind again.
            let env = if filtered { env } else { lenient };
            let mut pending = VecDeque::from([paths]);
            let mut checked_missing = false;
            let mut false_hints = 0usize;
            while let Some(mut batch) = pending.pop_front() {
                match self.add(ctx, wt, batch.iter().copied(), env).await {
                    Ok(()) | Err(GitError::Failed { code: Some(1), .. }) => (),
                    Err(GitError::Failed { stderr_tail, .. }) => {
                        if filtered && !checked_missing {
                            checked_missing = true;
                            let missing = match missing_filters.get(filter).copied() {
                                Some(missing) => missing,
                                None => {
                                    let missing = self
                                        .filter_command_missing(
                                            ctx,
                                            wt,
                                            filter,
                                            env,
                                            &mut exec_path,
                                        )
                                        .await?;
                                    missing_filters.insert(filter, missing);
                                    missing
                                }
                            };
                            if missing {
                                break;
                            }
                        }
                        attempts += 1;
                        if attempts > FATAL_BUDGET {
                            return Err(GitError::Precondition(
                                "too many fatal filter or encoding failures to complete comparison"
                                    .into(),
                            ));
                        }
                        if batch.len() == 1 {
                            continue;
                        }
                        // Never drop a path based solely on stderr (lossy UTF-8,
                        // ambiguous quotes, embedded newlines, or filter-emitted
                        // stderr could blame a readable file). Use stderr only as a
                        // hint to verify the candidate alone before discarding it.
                        if false_hints < MAX_FALSE_HINTS
                            && let Some(pos) = failed_path_in_stderr(&stderr_tail, filter)
                                .and_then(|name| batch.iter().position(|p| *p == name))
                        {
                            let candidate = batch.remove(pos);
                            match self.add(ctx, wt, [candidate], env).await {
                                Ok(()) | Err(GitError::Failed { code: Some(1), .. }) => {
                                    // False hint: candidate did not fail fatally on its own
                                    // (and is already staged if readable). Bisect the rest.
                                    false_hints += 1;
                                    if batch.len() == 1 {
                                        pending.push_back(batch);
                                    } else if !batch.is_empty() {
                                        let (first, second) = batch.split_at(batch.len() / 2);
                                        pending.push_back(first.to_vec());
                                        pending.push_back(second.to_vec());
                                    }
                                }
                                Err(GitError::Failed { .. }) => {
                                    // Confirmed: candidate fails fatally on its own.
                                    attempts += 1;
                                    if attempts > FATAL_BUDGET {
                                        return Err(GitError::Precondition(
                                            "too many fatal filter or encoding failures to complete comparison"
                                                .into(),
                                        ));
                                    }
                                    if !batch.is_empty() {
                                        pending.push_front(batch);
                                    }
                                }
                                Err(e) => return Err(e),
                            }
                        } else {
                            let (first, second) = batch.split_at(batch.len() / 2);
                            pending.push_back(first.to_vec());
                            pending.push_back(second.to_vec());
                        }
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    /// Queries a single config key for missing-filter detection. Exit 1 means
    /// genuinely unset; other config errors, overflow, or non-UTF-8 values are
    /// treated as uncertainty rather than absence.
    async fn config_get_for_filter(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        argv: &[&str],
    ) -> Result<ConfigLookup, GitError> {
        match self.run(ctx, wt, &args(argv), false, None, &[]).await {
            Ok(out) => {
                if out.overflow {
                    return Ok(ConfigLookup::Uncertain);
                }
                let Ok(mut text) = String::from_utf8(out.bytes) else {
                    return Ok(ConfigLookup::Uncertain);
                };
                if text.ends_with('\n') {
                    text.pop();
                }
                Ok(ConfigLookup::Set(text))
            }
            Err(GitError::Failed { code: Some(1), .. }) => Ok(ConfigLookup::Unset),
            Err(GitError::Failed { .. } | GitError::Precondition(_)) => Ok(ConfigLookup::Uncertain),
            Err(e) => Err(e),
        }
    }

    async fn git_exec_path(&self, ctx: &GitCtx, wt: &Path) -> Result<Option<OsString>, GitError> {
        match self
            .run(ctx, wt, &args(&["--exec-path"]), false, None, &[])
            .await
        {
            Ok(out) => {
                if out.overflow {
                    return Ok(None);
                }
                let bytes = out.bytes.strip_suffix(b"\n").unwrap_or(&out.bytes);
                Ok(Some(OsString::from_vec(bytes.to_vec())))
            }
            Err(GitError::Failed { .. } | GitError::Precondition(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn effective_path(&self, env: &Env) -> Option<OsString> {
        resolve_effective_path(env, &self.base_env, std::env::var_os("PATH"))
    }

    /// True only when the filter is required, its effective configured command
    /// (`process` before `clean`) is a single literal executable token, and
    /// every candidate path in the subprocess's effective search path (including
    /// `git --exec-path` and relative/empty `PATH` entries resolved against `wt`)
    /// is demonstrably absent. Any config error, uncertain syntax/expansion,
    /// unset `PATH`, or metadata error returns `Ok(false)`.
    async fn filter_command_missing(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        filter: &[u8],
        env: &Env,
        exec_path_cache: &mut Option<Option<OsString>>,
    ) -> Result<bool, GitError> {
        let Ok(name) = std::str::from_utf8(filter) else {
            return Ok(false);
        };
        if name.is_empty() {
            return Ok(false);
        }
        match self
            .config_get_for_filter(
                ctx,
                wt,
                &[
                    "config",
                    "--bool",
                    "--get",
                    &format!("filter.{name}.required"),
                ],
            )
            .await?
        {
            ConfigLookup::Set(val) if val == "true" => (),
            _ => return Ok(false),
        }
        let command = match self
            .config_get_for_filter(
                ctx,
                wt,
                &["config", "--get", &format!("filter.{name}.process")],
            )
            .await?
        {
            ConfigLookup::Set(cmd) => cmd,
            ConfigLookup::Uncertain => return Ok(false),
            ConfigLookup::Unset => match self
                .config_get_for_filter(
                    ctx,
                    wt,
                    &["config", "--get", &format!("filter.{name}.clean")],
                )
                .await?
            {
                ConfigLookup::Set(cmd) => cmd,
                ConfigLookup::Unset | ConfigLookup::Uncertain => return Ok(false),
            },
        };
        let Some(program) = literal_executable_token(&command) else {
            return Ok(false);
        };
        let candidates = if program.contains('/') {
            vec![wt.join(program)]
        } else {
            // Do not equate unset PATH with empty PATH: Git falls back to its
            // compile-time default PATH when PATH is unset.
            let Some(search_path) = self.effective_path(env) else {
                return Ok(false);
            };
            let exec_path = match exec_path_cache {
                Some(cached) => cached.as_ref(),
                None => {
                    let queried = self.git_exec_path(ctx, wt).await?;
                    exec_path_cache.insert(queried).as_ref()
                }
            };
            let Some(exec_path) = exec_path else {
                return Ok(false);
            };
            candidate_paths(program, wt, exec_path, &search_path)
        };
        self.blocking(ctx, move || {
            Ok(candidates.iter().all(|path| path_demonstrably_absent(path)))
        })
        .await
    }

    /// In a partial clone, fetches the content a comparison needs: the real
    /// objects come first here, so git keeps what it fetches. The new files are
    /// only looked up in the snapshot, and nothing of it is written.
    pub(crate) async fn fetch_missing(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        base: &str,
        snapshot: &Snapshot,
    ) -> Result<(), GitError> {
        let key = ["--get-regexp", r"^remote\..*\.promisor$"];
        if self.config_list(ctx, wt, &key).await?.is_empty() {
            return Ok(());
        }
        let env = [
            (
                "GIT_INDEX_FILE".into(),
                snapshot.dir.path().join("index").into(),
            ),
            (
                "GIT_ALTERNATE_OBJECT_DIRECTORIES".into(),
                alternate(&snapshot.dir.path().join("objects")),
            ),
        ];
        let argv = crate::changes::diff_args(&["--numstat"], base);
        self.run(ctx, wt, &argv, false, None, &env).await?;
        Ok(())
    }
}

/// Extracts an advisory hint for the path git blamed in a fatal `LC_ALL=C`
/// clean-filter or encoding error, if present. Callers must never drop a path
/// solely on this hint; they must verify the path individually before treating
/// it as failed.
fn failed_path_in_stderr<'a>(stderr_tail: &'a str, filter: &[u8]) -> Option<&'a [u8]> {
    let filter_suffix = (!filter.is_empty()).then(|| {
        format!(
            ": clean filter '{}' failed",
            String::from_utf8_lossy(filter)
        )
    });
    for line in stderr_tail.lines().rev() {
        let Some(rest) = line.strip_prefix("fatal: ") else {
            continue;
        };
        if let Some(suffix) = &filter_suffix
            && let Some(path) = rest.strip_suffix(suffix.as_str())
        {
            return Some(path.as_bytes());
        }
        if let Some(after) = rest.strip_prefix("failed to encode '")
            && let Some((path, _)) = after.split_once("' from ")
        {
            return Some(path.as_bytes());
        }
        if let Some(after) = rest.strip_prefix("BOM is required in '")
            && let Some((path, _)) = after.split_once("' if encoded as ")
        {
            return Some(path.as_bytes());
        }
    }
    None
}

enum ConfigLookup {
    Set(String),
    Unset,
    Uncertain,
}

/// Conservative recognizer accepting only a single literal executable token
/// with no arguments, quoting, expansion, shell syntax, `%f`, or shell builtin.
fn literal_executable_token(command: &str) -> Option<&str> {
    let token = command.trim_matches(|c| matches!(c, ' ' | '\t'));
    if token.is_empty()
        || token == "."
        || token == ".."
        || token.ends_with('/')
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b'+'))
    {
        return None;
    }
    if !token.contains('/') && is_shell_builtin(token) {
        return None;
    }
    Some(token)
}

fn is_shell_builtin(name: &str) -> bool {
    matches!(
        name,
        "alias"
            | "autoload"
            | "bg"
            | "bind"
            | "break"
            | "builtin"
            | "caller"
            | "case"
            | "cd"
            | "command"
            | "compgen"
            | "complete"
            | "compopt"
            | "continue"
            | "coproc"
            | "declare"
            | "dirs"
            | "disown"
            | "do"
            | "done"
            | "echo"
            | "elif"
            | "else"
            | "emulate"
            | "enable"
            | "esac"
            | "eval"
            | "exec"
            | "exit"
            | "export"
            | "false"
            | "fc"
            | "fg"
            | "fi"
            | "for"
            | "function"
            | "getopts"
            | "hash"
            | "help"
            | "history"
            | "if"
            | "in"
            | "jobs"
            | "kill"
            | "let"
            | "local"
            | "logout"
            | "mapfile"
            | "newgrp"
            | "popd"
            | "printf"
            | "pushd"
            | "pwd"
            | "read"
            | "readarray"
            | "readonly"
            | "return"
            | "select"
            | "set"
            | "setopt"
            | "shift"
            | "shopt"
            | "source"
            | "suspend"
            | "test"
            | "then"
            | "time"
            | "times"
            | "trap"
            | "true"
            | "type"
            | "typeset"
            | "ulimit"
            | "umask"
            | "unalias"
            | "unset"
            | "unsetopt"
            | "until"
            | "vared"
            | "wait"
            | "whence"
            | "while"
            | "zmodload"
    )
}

fn resolve_effective_path(
    env: &Env,
    base_env: &Env,
    inherited: Option<OsString>,
) -> Option<OsString> {
    env.iter()
        .rev()
        .find(|(key, _)| key == "PATH")
        .or_else(|| base_env.iter().rev().find(|(key, _)| key == "PATH"))
        .map(|(_, value)| value.clone())
        .or(inherited)
}

/// Candidate paths checked for a literal executable token, matching Git's
/// `setup_path` (`git --exec-path` prepended to `PATH`) with empty and relative
/// entries resolved against `wt`.
fn candidate_paths(
    program: &str,
    wt: &Path,
    exec_path: &OsStr,
    search_path: &OsStr,
) -> Vec<PathBuf> {
    if program.contains('/') {
        return vec![wt.join(program)];
    }
    std::env::split_paths(exec_path)
        .chain(std::env::split_paths(search_path))
        .map(|dir| wt.join(dir).join(program))
        .collect()
}

/// True only when filesystem metadata demonstrates that no entry exists at
/// `path`. Existing entries (even non-executable) and metadata errors such as
/// `PermissionDenied` or `ELOOP` return `false` (uncertain).
fn path_demonstrably_absent(path: &Path) -> bool {
    matches!(
        std::fs::metadata(path),
        Err(e) if matches!(
            e.kind(),
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_failed_path_from_fatal_filter_and_encoding_stderr() {
        assert_eq!(
            failed_path_in_stderr(
                "error: external filter './f' failed 1\nfatal: bad01.dat: clean filter 'mixed' failed\n",
                b"mixed",
            ),
            Some(b"bad01.dat".as_slice())
        );
        assert_eq!(
            failed_path_in_stderr(
                "fatal: failed to encode 'bad0.u16' from UTF-16 to UTF-8\n",
                b"",
            ),
            Some(b"bad0.u16".as_slice())
        );
        assert_eq!(
            failed_path_in_stderr(
                "fatal: BOM is required in 'bad1.u16' if encoded as 'UTF-16'\n",
                b"",
            ),
            Some(b"bad1.u16".as_slice())
        );
        assert_eq!(failed_path_in_stderr("unrelated\n", b"mixed"), None);
    }

    #[test]
    fn literal_executable_token_accepts_only_single_literal_tokens() {
        assert_eq!(
            literal_executable_token("git-lfs-is-not-installed"),
            Some("git-lfs-is-not-installed")
        );
        assert_eq!(
            literal_executable_token("  ./hooks/bin/filter_1.2+a \t"),
            Some("./hooks/bin/filter_1.2+a")
        );
        assert_eq!(
            literal_executable_token("/usr/local/bin/my-filter"),
            Some("/usr/local/bin/my-filter")
        );
        for uncertain in [
            "",
            "   ",
            ".",
            "..",
            "hooks/bin/",
            "mixedfilter %f",
            "./hooks/bin/%f",
            "~/bin/mixedfilter",
            "~/bin/mixedfilter %f",
            "git-lfs clean -- %f",
            "'mixedfilter'",
            "\"mixedfilter\"",
            "$FILTER",
            "FOO=1 mixedfilter",
            "mixedfilter; true",
            "mixedfilter\n",
            "false",
            "true",
            "eval",
            "exec",
            "command",
        ] {
            assert_eq!(
                literal_executable_token(uncertain),
                None,
                "must be uncertain: {uncertain:?}"
            );
        }
    }

    #[test]
    fn candidate_paths_resolves_exec_path_relative_and_empty_entries_against_wt() {
        let wt = Path::new("/tmp/fake-wt");
        let exec = OsStr::new("/usr/lib/git-core");
        assert_eq!(
            candidate_paths("mixedfilter", wt, exec, OsStr::new("hooks/bin::/usr/bin:")),
            vec![
                PathBuf::from("/usr/lib/git-core/mixedfilter"),
                PathBuf::from("/tmp/fake-wt/hooks/bin/mixedfilter"),
                PathBuf::from("/tmp/fake-wt/mixedfilter"),
                PathBuf::from("/usr/bin/mixedfilter"),
                PathBuf::from("/tmp/fake-wt/mixedfilter"),
            ]
        );
        assert_eq!(
            candidate_paths("mixedfilter", wt, OsStr::new("hooks/exec"), OsStr::new("")),
            vec![
                PathBuf::from("/tmp/fake-wt/hooks/exec/mixedfilter"),
                PathBuf::from("/tmp/fake-wt/mixedfilter"),
            ]
        );
        assert_eq!(
            candidate_paths("./hooks/missing", wt, exec, OsStr::new("/usr/bin")),
            vec![PathBuf::from("/tmp/fake-wt/./hooks/missing")]
        );
    }

    #[test]
    fn resolve_effective_path_distinguishes_unset_from_empty_path() {
        let empty: Env = vec![];
        assert_eq!(resolve_effective_path(&empty, &empty, None), None);
        assert_eq!(
            resolve_effective_path(&empty, &empty, Some(OsString::from("/usr/bin"))),
            Some(OsString::from("/usr/bin"))
        );
        let base_empty_path: Env = vec![(OsString::from("PATH"), OsString::from(""))];
        assert_eq!(
            resolve_effective_path(&empty, &base_empty_path, Some(OsString::from("/usr/bin"))),
            Some(OsString::from(""))
        );
        let env_override: Env = vec![(OsString::from("PATH"), OsString::from("hooks/bin"))];
        assert_eq!(
            resolve_effective_path(
                &env_override,
                &base_empty_path,
                Some(OsString::from("/usr/bin"))
            ),
            Some(OsString::from("hooks/bin"))
        );
    }

    #[test]
    fn metadata_errors_and_existing_files_are_not_demonstrably_absent() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        assert!(path_demonstrably_absent(&dir.path().join("nope")));
        let existing = dir.path().join("file");
        std::fs::write(&existing, b"").unwrap();
        assert!(!path_demonstrably_absent(&existing));
        assert!(path_demonstrably_absent(&existing.join("child")));

        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let probe = path_demonstrably_absent(&locked.join("child"));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Unless running as root (which bypasses 000 dir mode), EACCES must be uncertain.
        if rustix::process::geteuid().as_raw() != 0 {
            assert!(!probe, "PermissionDenied metadata error must be uncertain");
        }
    }
}
