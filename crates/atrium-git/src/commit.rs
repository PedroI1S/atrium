use crate::{
    Git, GitCtx, GitError,
    changes::{Change, FileState, changes, diff_args, file_state, mode_and_path},
    outcome::End,
    runner::{Input, Output, args, inherited_path},
    snapshot::{Snapshot, fields, nul_terminated},
};
use atrium_protocol::git::CommitRequest;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io::Write,
    os::unix::ffi::OsStrExt,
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

const INTENT_TO_ADD: u32 = 0x2000_0000;
/// Intent-to-add, skip-worktree and assume-unchanged. The other flags are a
/// cache, like the file times, and any command may refresh it.
const LASTING_FLAGS: u32 = INTENT_TO_ADD | 0x4000_8000;

#[derive(PartialEq, Eq)]
struct IndexEntry {
    /// `<mode> <object> <stage>\t<path>`
    staged: Vec<u8>,
    flags: u32,
}
impl IndexEntry {
    fn mode_and_path(&self) -> (&[u8], &[u8]) {
        mode_and_path(&self.staged).expect("parsed")
    }
    fn path(&self) -> &[u8] {
        self.mode_and_path().1
    }
}

/// What a validated request stands for.
struct Selection {
    selected: HashSet<Vec<u8>>,
    /// The files in the working tree.
    present: HashSet<Vec<u8>>,
    /// Deleted files that another selected file took the place of, as a folder
    /// or instead of one. Git drops them when it adds that file; named on its
    /// command line, it would look for them and find the other.
    replaced: HashSet<Vec<u8>>,
}

/// The folders a path lies in.
fn ancestors(path: &[u8]) -> impl Iterator<Item = &[u8]> {
    let slashes = path.iter().enumerate().filter(|(_, byte)| **byte == b'/');
    slashes.map(|(n, _)| &path[..n])
}

/// The abbreviated hash in the line git ends a commit with:
/// `[<branch> <hash>] <subject>`, or with a translated ` (root-commit)` or
/// `detached HEAD` before the hash. A branch name has no space, so the first
/// hash between a space and `] ` is it, whatever the subject says.
fn named_commit(output: &[u8]) -> Option<&str> {
    output
        .split(|b| *b == b'\n')
        .filter(|line| line.starts_with(b"["))
        .find_map(|line| {
            let range = line.windows(2).enumerate().find_map(|(n, pair)| {
                let start = line[..n].iter().rposition(|b| *b == b' ')? + 1;
                let hash = &line[start..n];
                let hex = hash.len() >= 4
                    && hash
                        .iter()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b));
                (pair == b"] " && hex).then_some(start..n)
            })?;
            std::str::from_utf8(&line[range]).ok()
        })
}

impl Git {
    async fn index_entries(&self, ctx: &GitCtx, wt: &Path) -> Result<Vec<IndexEntry>, GitError> {
        let argv = ["ls-files", "--stage", "--debug", "-z"];
        let listing = self.listing(ctx, wt, &argv, None, &vec![]).await?;
        // After each entry come lines about the file; the last holds the flags.
        let malformed = || GitError::Unknown("malformed index listing".into());
        let mut entries = Vec::new();
        let mut rest = listing.as_slice();
        while let Some(end) = rest.iter().position(|b| *b == 0) {
            let staged = rest[..end].to_vec();
            mode_and_path(&staged).ok_or_else(malformed)?;
            rest = &rest[end + 1..];
            let key = b"flags: ";
            let start = rest
                .windows(key.len())
                .position(|w| w == key)
                .ok_or_else(malformed)?
                + key.len();
            let end = start
                + rest[start..]
                    .iter()
                    .position(|b| *b == b'\n')
                    .ok_or_else(malformed)?;
            let flags = std::str::from_utf8(&rest[start..end])
                .ok()
                .and_then(|flags| u32::from_str_radix(flags, 16).ok())
                .ok_or_else(malformed)?;
            entries.push(IndexEntry {
                staged,
                flags: flags & LASTING_FLAGS,
            });
            rest = &rest[end + 1..];
        }
        Ok(entries)
    }

    /// HEAD's first-parent path since `from` (or to its root), newest first:
    /// each commit, followed by its parents.
    pub(crate) async fn path_to_head(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        from: Option<&str>,
    ) -> Result<Vec<Vec<String>>, GitError> {
        let range = from.map_or("HEAD".into(), |from| format!("{from}..HEAD"));
        let argv = ["rev-list", "--first-parent", "--parents", &range, "--"];
        let listing = self.text(ctx, wt, &argv).await?;
        let commits = listing.lines();
        Ok(commits
            .map(|line| line.split(' ').map(str::to_owned).collect())
            .collect())
    }

    /// S5's rules for the paths, all checked before anything is written.
    async fn select(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        paths: &[PathBuf],
        head: Option<&str>,
        index: &[IndexEntry],
    ) -> Result<Selection, GitError> {
        // What HEAD has counts too: a commit starts from it, not from the index.
        let tree = match head {
            Some(head) => {
                let argv = ["ls-tree", "-r", "-z", head];
                self.listing(ctx, wt, &argv, None, &vec![]).await?
            }
            None => vec![],
        };
        let tracked: HashMap<Vec<u8>, Vec<u8>> = fields(&tree)
            .filter_map(mode_and_path)
            .chain(index.iter().map(IndexEntry::mode_and_path))
            .map(|(mode, path)| (path.to_vec(), mode.to_vec()))
            .collect();
        let raw = |path: &PathBuf| path.as_os_str().as_bytes().to_vec();
        let selected: HashSet<_> = paths.iter().map(raw).collect();
        let files: Vec<_> = paths
            .iter()
            .map(|path| (path.clone(), tracked.get(&raw(path)).cloned()))
            .collect();
        let root = wt.to_owned();
        let states = self
            .blocking(ctx, move || {
                let states = files
                    .iter()
                    .map(|(path, mode)| Ok((raw(path), file_state(&root, path, mode.as_deref())?)));
                states.collect::<Result<HashMap<_, _>, GitError>>()
            })
            .await?;
        let present: HashSet<_> = states
            .iter()
            .filter(|(_, state)| **state == FileState::Present)
            .map(|(path, _)| path.clone())
            .collect();
        // Adding a file drops what is tracked in its place: all of that must
        // be selected too.
        let unselected = |path: &[u8]| tracked.contains_key(path) && !selected.contains(path);
        let folders: HashSet<_> = present.iter().flat_map(|path| ancestors(path)).collect();
        let below = |path: &[u8]| ancestors(path).any(|a| present.contains(a));
        if folders.iter().any(|folder| unselected(folder))
            || tracked.keys().any(|path| unselected(path) && below(path))
        {
            return Err(one_change());
        }
        let mut replaced = HashSet::new();
        for (path, state) in states {
            if folders.contains(path.as_slice()) || below(&path) {
                replaced.insert(path);
            } else if state == FileState::Replaced {
                return Err(one_change());
            }
        }
        Ok(Selection {
            selected,
            present,
            replaced,
        })
    }

    /// A rename needs both its names (S5, CR-37): one that the index records,
    /// or one from a deletion to a selected file.
    async fn check_renames(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        head: &str,
        selection: &Selection,
    ) -> Result<(), GitError> {
        let present: Vec<_> = selection.present.iter().map(Vec::as_slice).collect();
        let snapshot = self.selected_snapshot(ctx, wt, &present).await?;
        self.fetch_missing(ctx, wt, head, &snapshot).await?;
        let mut listings = Vec::new();
        for env in [&vec![], &snapshot.env] {
            listings.push(self.renames(ctx, wt, head, env).await?);
        }
        let selected = |path: &[u8]| selection.selected.contains(path);
        let half = |change: &Change| {
            change
                .old
                .is_some_and(|old| selected(old) != selected(change.path))
        };
        if !listings
            .iter()
            .flat_map(|names| changes(names))
            .any(|change| half(&change))
        {
            return Ok(());
        }
        // Between equal files git pairs by name, so another file can take the
        // place of a selected partner. What counts is that each selected name
        // has a partner as good as that in the commit itself.
        let env = self
            .selection_only(ctx, wt, head, selection, &snapshot)
            .await?;
        let commit = self.renames(ctx, wt, head, &env).await?;
        let mut partners = HashMap::new();
        for change in changes(&commit) {
            if let Some(old) = change.old {
                partners.extend([(old, change.score), (change.path, change.score)]);
            }
        }
        for change in listings.iter().flat_map(|names| changes(names)) {
            let score = if half(&change) { change.score } else { 0 };
            let complete =
                |path| !selected(path) || partners.get(path).is_some_and(|s| *s >= score);
            if change
                .old
                .is_some_and(|old| !complete(old) || !complete(change.path))
            {
                return Err(GitError::Invalid("a rename requires both file ids".into()));
            }
        }
        Ok(())
    }
    /// Copies are left out: the file they come from doesn't change.
    async fn renames(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        head: &str,
        env: &[(OsString, OsString)],
    ) -> Result<Vec<u8>, GitError> {
        let argv = diff_args(&["--name-status", "--diff-filter=R", "-z"], head);
        let names = self.run(ctx, wt, &argv, false, None, env).await?;
        if names.overflow {
            return Err(GitError::Precondition("rename listing too large".into()));
        }
        Ok(names.bytes)
    }
    /// Makes a second index in the snapshot: `head` and the selection, which
    /// is what the commit will have.
    async fn selection_only(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        head: &str,
        selection: &Selection,
        snapshot: &Snapshot,
    ) -> Result<Vec<(OsString, OsString)>, GitError> {
        let staged = ["ls-files", "--stage", "-z"];
        let staged = self.listing(ctx, wt, &staged, None, &snapshot.env).await?;
        let gone = format!("0 {}\t", "0".repeat(head.len()));
        let gone: Vec<_> = selection
            .selected
            .difference(&selection.present)
            .map(|path| [gone.as_bytes(), path].concat())
            .collect();
        let added = fields(&staged).filter(|entry| {
            mode_and_path(entry).is_some_and(|(_, path)| selection.present.contains(path))
        });
        let entries = nul_terminated(gone.iter().map(Vec::as_slice).chain(added));
        let mut env = snapshot.env.clone();
        env.push(("GIT_INDEX_FILE".into(), snapshot.second_index()));
        let argv = args(&["read-tree", head]);
        self.run(ctx, wt, &argv, false, None, &env).await?;
        let argv = args(&["update-index", "-z", "--index-info"]);
        self.run(ctx, wt, &argv, false, Some(entries), &env).await?;
        Ok(env)
    }

    pub(crate) async fn commit_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        req: &CommitRequest,
        paths: &[PathBuf],
    ) -> Result<String, GitError> {
        let expected = req.expected_head.as_deref();
        let checks = async {
            if let Some(head) = expected {
                crate::repository::semantic(head)?;
            }
            if self.head(ctx, wt).await?.as_deref() != expected {
                return Err(GitError::HeadMoved);
            }
            let index = self.index_entries(ctx, wt).await?;
            let selection = self.select(ctx, wt, paths, expected, &index).await?;
            if let Some(head) = expected {
                self.check_renames(ctx, wt, head, &selection).await?;
            }
            Ok((index, selection))
        };
        let (before, selection) = checks.await.map_err(|e| cleaned(e, true))?;
        let mut added = selection.present.clone();
        for entry in &before {
            added.remove(entry.path());
        }

        let mut ending = End::NotStarted;
        // Whether anything was written yet.
        let mut begun = false;
        let write = async {
            if !added.is_empty() {
                let argv = args(&[
                    "add",
                    "--intent-to-add",
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ]);
                let input = Some(nul_terminated(added.iter().map(Vec::as_slice)));
                let (_, intents) = self.run_write(ctx, wt, &argv, false, input.into()).await?;
                begun = true;
                intents?;
            }
            if self.head(ctx, wt).await?.as_deref() != expected {
                return Err(GitError::HeadMoved);
            }
            let mut pathspecs = Vec::new();
            for path in selection.selected.difference(&selection.replaced) {
                pathspecs.extend_from_slice(b":(top,literal)");
                pathspecs.extend_from_slice(path);
                pathspecs.push(0);
            }
            // The message takes the only stdin there is.
            let file = nameless(&pathspecs).map_err(GitError::Spawn)?;
            let argv = args(&[
                "commit",
                "--only",
                "-F",
                "-",
                "--pathspec-file-nul",
                &format!("--pathspec-from-file={}", inherited_path(&file)),
            ]);
            let input = Input {
                stdin: Some(req.message.as_bytes().to_vec()),
                file: Some(file),
                check: None,
            };
            let (end, output) = self.run_write(ctx, wt, &argv, true, input).await?;
            begun = true;
            ending = end;
            output
        };
        let result = match write.await {
            Err(error) if !begun => return Err(cleaned(error, true)),
            result => result,
        };

        let (git, cleanup) = self.cleaning(ctx);
        let ours = match ending {
            End::NotStarted | End::Nonzero => None,
            End::Zero | End::Interrupted => {
                let output = result.as_ref().ok();
                let ours = git.our_commit(&cleanup, wt, req, &selection.selected, output);
                Some(ours.await)
            }
        };
        if let Some(Ok(commit)) = ours {
            return Ok(commit);
        }
        let (result, ours) = match (result, ours) {
            (Ok(_), Some(Err(unproven))) => return Err(unproven),
            (Ok(_), _) => unreachable!("exit 0 is always attributed"),
            (Err(error), ours) => (error, ours),
        };
        let unmoved = git
            .head(&cleanup, wt)
            .await
            .map(|head| head.as_deref() == expected);
        // Interrupted, and HEAD isn't where it was: leave replacement and index untouched.
        if matches!(unmoved, Ok(false))
            && let Some(Err(unproven)) = ours
        {
            return Err(unproven);
        }
        let displaced = match unmoved {
            Ok(true) => Some(&selection.replaced),
            _ => None,
        };
        let restored = git
            .restore_index(&cleanup, wt, &before, &added, displaced)
            .await
            .unwrap_or(false);
        match result {
            error @ GitError::HeadMoved => Err(error),
            error => Err(cleaned(error, restored && matches!(unmoved, Ok(true)))),
        }
    }

    /// The commit this operation made on `expected_head` (S5, CR-39). Git's
    /// `output`, after exit 0, names it if its only parent is `expected_head`
    /// and it remains in HEAD's first-parent history; if the named commit has
    /// disappeared from HEAD's first-parent history without proof of
    /// attribution, return `Unknown` and leave the replacement intact. Without
    /// that name, only a commit with the same parent, files and message can be
    /// ours.
    async fn our_commit(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        req: &CommitRequest,
        selected: &HashSet<Vec<u8>>,
        output: Option<&Output>,
    ) -> Result<String, GitError> {
        let unproven = |_| {
            GitError::Unknown(
                "a commit may have landed; HEAD moved without proof of our commit".into(),
            )
        };
        let expected = req.expected_head.as_slice();
        let path = self
            .path_to_head(ctx, wt, req.expected_head.as_deref())
            .await
            .map_err(unproven)?;
        let child = path.last().filter(|commit| commit[1..] == *expected);
        if let Some(name) = output.and_then(|output| named_commit(&output.bytes))
            && let Ok(found) = self
                .text(ctx, wt, &["rev-list", "--no-walk", "--parents", name, "--"])
                .await
            && found.starts_with(name)
        {
            let named: Vec<_> = found.split(' ').map(str::to_owned).collect();
            if named[1..] != *expected {
                return Err(GitError::Unknown(format!(
                    "commit {} landed on top of another one, made at the same moment",
                    named[0]
                )));
            }
            if path.contains(&named) {
                return Ok(named[0].clone());
            }
            return Err(GitError::Unknown(format!(
                "a commit may have landed, but HEAD moved away from commit {} without proof of attribution",
                named[0]
            )));
        }
        if let Some([commit, ..]) = child.map(Vec::as_slice)
            && self
                .changes_exactly(ctx, wt, commit, selected)
                .await
                .map_err(unproven)?
            && self
                .has_message(ctx, wt, commit, &req.message)
                .await
                .map_err(unproven)?
        {
            return Ok(commit.clone());
        }
        Err(unproven(GitError::HeadMoved))
    }
    async fn changes_exactly(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        commit: &str,
        paths: &HashSet<Vec<u8>>,
    ) -> Result<bool, GitError> {
        let argv = [
            "diff-tree",
            "--root",
            "--no-commit-id",
            "--no-renames",
            "--name-only",
            "-r",
            "-z",
            commit,
        ];
        let names = self.listing(ctx, wt, &argv, None, &vec![]).await?;
        Ok(
            fields(&names).count() == paths.len()
                && fields(&names).all(|path| paths.contains(path)),
        )
    }
    /// The commit object has the message as git stored it: no setting recodes
    /// it or puts a signature before it.
    async fn has_message(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        commit: &str,
        message: &str,
    ) -> Result<bool, GitError> {
        let argv = ["cat-file", "commit", commit];
        let object = self.listing(ctx, wt, &argv, None, &vec![]).await?;
        let Some(end) = object.windows(2).position(|pair| pair == b"\n\n") else {
            return Ok(false);
        };
        let mut tidy = Vec::new();
        for text in [&object[end + 2..], message.as_bytes()] {
            let argv = ["stripspace"];
            let text = Some(text.to_vec());
            tidy.push(self.listing(ctx, wt, &argv, text, &vec![]).await?);
        }
        Ok(tidy[0] == tidy[1])
    }

    /// Undoes `add --intent-to-add`: what is still only an intent goes, and
    /// the `displaced` deletions, which it made, are taken back. An entry with
    /// content is somebody else's by now. True if the index is as it was.
    async fn restore_index(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        before: &[IndexEntry],
        added: &HashSet<Vec<u8>>,
        displaced: Option<&HashSet<Vec<u8>>>,
    ) -> Result<bool, GitError> {
        let now = self.index_entries(ctx, wt).await?;
        let intents = now
            .iter()
            .filter(|entry| entry.flags & INTENT_TO_ADD != 0 && added.contains(entry.path()))
            .map(IndexEntry::path);
        let intents = nul_terminated(intents);
        let kept: HashSet<_> = now.iter().map(IndexEntry::path).collect();
        let lost = before.iter().filter(|entry| {
            displaced.is_some_and(|paths| paths.contains(entry.path()))
                && !kept.contains(entry.path())
        });
        let lost = nul_terminated(lost.map(|entry| entry.staged.as_slice()));
        if intents.is_empty() && lost.is_empty() {
            return Ok(now == before);
        }
        for (option, input) in [("--force-remove", intents), ("--index-info", lost)] {
            if !input.is_empty() {
                let mut argv = args(&["update-index", "-z", option]);
                if option == "--force-remove" {
                    argv.push("--stdin".into());
                }
                self.run(ctx, wt, &argv, false, Some(input), &[]).await?;
            }
        }
        Ok(self.index_entries(ctx, wt).await? == before)
    }
}

/// A file with this content and without a name, open only for reading. Nothing
/// would remove one that a killed daemon leaves in the temp folder, so nothing
/// is written while it still has its name.
fn nameless(content: &[u8]) -> std::io::Result<std::fs::File> {
    let (mut writer, path) = tempfile::NamedTempFile::new()?.into_parts();
    let reader = std::fs::File::open(&path)?;
    path.close()?;
    writer.write_all(content)?;
    Ok(reader)
}

fn one_change() -> GitError {
    GitError::Invalid(
        "a file that became a folder, or a folder that became a file, is one change: \
         it requires the removed and the new file ids"
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gits_summary_names_the_commit() {
        for (output, name) in [
            ("[main 5d0749c] subject\n 1 file changed\n", Some("5d0749c")),
            ("[main (root-commit) 5d0749c] subject\n", Some("5d0749c")),
            ("[br]x 5d0749c] a] abc1234] b\n", Some("5d0749c")),
            ("[detached HEAD 5d07] \n", Some("5d07")),
            ("[HEAD destacado 5d0749c] título\n", Some("5d0749c")),
            (
                "a line of a hook abc1234] x\n[main 5d0749c] s\n",
                Some("5d0749c"),
            ),
            ("[lint] ok\n[main 5d0749c] s\n", Some("5d0749c")),
            ("[INFO DEAD] ok\n[main 5d0749c] s\n", Some("5d0749c")),
            ("[main 5d0] subject abc1234\n", None),
            ("[main] subject\n", None),
            ("", None),
        ] {
            assert_eq!(named_commit(output.as_bytes()), name, "{output:?}");
        }
    }

    #[test]
    fn a_nameless_file_is_read_only() {
        use std::{io::Read, os::unix::fs::MetadataExt};
        let mut file = nameless(b"content").unwrap();
        assert_eq!(file.metadata().unwrap().nlink(), 0);
        assert!(file.write_all(b"other").is_err());
        let mut content = Vec::new();
        file.read_to_end(&mut content).unwrap();
        assert_eq!(content, b"content");
    }

    #[test]
    fn ancestors_are_the_folders_of_a_path() {
        let of = |path: &'static [u8]| ancestors(path).collect::<Vec<_>>();
        assert!(of(b"a").is_empty());
        assert_eq!(of(b"a/b/c"), [&b"a"[..], b"a/b"]);
    }
}
