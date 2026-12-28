#![allow(dead_code)]
use atrium_git::{Git, GitCtx, OwnedTree, Repo};
use atrium_host::{
    BoxFuture,
    supervise::{CancelToken, ProcessId, ProcessIdentity, ProcessOwner, ProcessRecorder},
};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
/// The id of the worktree that Atrium makes in these tests (S7).
pub const MARK: &str = "wt_0123456789abcdef";
/// Marks a complete worktree, and is what its removal asks for.
pub fn owned(git: &Git, repo: &Repo, path: &Path) -> OwnedTree<'static> {
    let owned = tree(path);
    git.mark_worktree(repo, path, owned).unwrap();
    owned
}
/// The folder that is at `path` now, without marking it.
pub fn tree(path: &Path) -> OwnedTree<'static> {
    use std::os::unix::fs::MetadataExt;
    OwnedTree {
        ino: std::fs::symlink_metadata(path).unwrap().ino(),
        mark: MARK,
    }
}
pub struct Recorder(pub Mutex<Vec<String>>);
impl ProcessRecorder for Recorder {
    fn intent(&self, _: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>> {
        Box::pin(async {
            self.0.lock().unwrap().push("intent".into());
            Ok(ProcessId(1))
        })
    }
    fn start(&self, _: ProcessId, _: bool, spawn: &mut dyn FnMut()) -> bool {
        spawn();
        true
    }
    fn confirm(&self, _: ProcessId, _: &ProcessIdentity) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async {
            self.0.lock().unwrap().push("confirm".into());
            Ok(())
        })
    }
    fn clear(&self, _: ProcessId) -> BoxFuture<'_, ()> {
        Box::pin(async {
            self.0.lock().unwrap().push("clear".into());
        })
    }
    fn unverified(&self, _: ProcessId, _: &str) -> BoxFuture<'_, ()> {
        Box::pin(async {
            self.0.lock().unwrap().push("unverified".into());
        })
    }
}
/// Writes an executable through a child process. A write descriptor held here
/// could be inherited by a process another test starts at that moment, and
/// running the file would fail with `ETXTBSY`.
pub fn executable(path: &Path, body: impl AsRef<[u8]>) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let source = path.with_extension("source");
    std::fs::write(&source, body).unwrap();
    let status = std::process::Command::new("install")
        .args(["-m", "700"])
        .args([&source, path])
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::remove_file(source).unwrap();
}
pub struct Fixture {
    pub dir: tempfile::TempDir,
    canonical: PathBuf,
    pub git: Git,
    pub ctx: GitCtx,
    pub recorder: Arc<Recorder>,
}
impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}
/// Returns whether the filesystem at `dir` accepts raw non-UTF-8 filenames
/// (e.g. ext4/tmpfs on Linux; APFS on macOS rejects invalid UTF-8 with EILSEQ).
pub fn supports_non_utf8_filenames(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStringExt;
    let probe = dir.join(OsString::from_vec(b".atrium-utf8-probe-\xff".to_vec()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}
impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let canonical = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(canonical.join("hooks")).unwrap();
        std::fs::create_dir(canonical.join("home")).unwrap();
        std::fs::create_dir_all(canonical.join("template/hooks")).unwrap();
        std::fs::create_dir_all(canonical.join("template/info")).unwrap();
        let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
        let env = Self::env_for(&canonical);
        let git = Git::new(None, env, canonical.join("hooks"), recorder.clone());
        let ctx = GitCtx {
            owner: ProcessOwner::Git {
                op: None,
                root: None,
                worktree: None,
                path: canonical.clone(),
            },
            deadline: Instant::now() + Duration::from_secs(120),
            cancel: CancelToken::default(),
        };
        let f = Self {
            dir,
            canonical,
            git,
            ctx,
            recorder,
        };
        f.cmd(&["init", "-b", "main"]);
        f.write(".git/info/exclude", "/hooks/\n/home/\n/template/\n");
        f.write("initial", "initial\n");
        f.cmd(&["add", "initial"]);
        f.cmd(&["commit", "-m", "initial"]);
        f
    }
    fn env_for(root: &Path) -> Vec<(OsString, OsString)> {
        vec![
            ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            (
                "GIT_TEMPLATE_DIR".into(),
                root.join("template").into_os_string(),
            ),
            ("HOME".into(), root.join("home").into_os_string()),
            ("GIT_AUTHOR_NAME".into(), "Test".into()),
            ("GIT_AUTHOR_EMAIL".into(), "test@example.invalid".into()),
            ("GIT_COMMITTER_NAME".into(), "Test".into()),
            ("GIT_COMMITTER_EMAIL".into(), "test@example.invalid".into()),
        ]
    }
    pub fn base_env(&self) -> Vec<(OsString, OsString)> {
        Self::env_for(&self.canonical)
    }
    pub fn template_dir(&self) -> PathBuf {
        self.canonical.join("template")
    }
    pub fn path(&self) -> &Path {
        &self.canonical
    }
    pub fn program(&self, body: &str) -> Git {
        let path = self.path().join("hooks/git-wrapper");
        executable(&path, body);
        Git::new(
            Some(path),
            self.base_env(),
            self.path().join("hooks/empty"),
            self.recorder.clone(),
        )
    }
    pub fn write(&self, path: impl AsRef<Path>, text: impl AsRef<[u8]>) {
        std::fs::write(self.path().join(path), text).unwrap();
    }
    /// Marks a branch that git made as one that Atrium made.
    pub fn mark(&self, branch: &str) {
        self.cmd(&["config", &format!("branch.{branch}.atrium-id"), MARK]);
    }
    pub fn cmd(&self, argv: &[&str]) -> String {
        self.at(self.path(), argv)
    }
    pub fn at(&self, path: &Path, argv: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(path)
            .args(argv)
            .envs(self.base_env())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{argv:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim_end().into()
    }
    pub fn id(path: impl AsRef<std::ffi::OsStr>) -> atrium_protocol::git::FileId {
        use std::os::unix::ffi::OsStrExt;
        atrium_protocol::git::FileId(
            path.as_ref()
                .as_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        )
    }
    pub fn hook(&self, name: &str, body: &str) {
        executable(&self.path().join(".git/hooks").join(name), body);
    }
    /// A commit of these paths on the current HEAD.
    pub fn request<P: AsRef<std::ffi::OsStr>>(
        &self,
        files: &[P],
        message: &str,
    ) -> atrium_protocol::git::CommitRequest {
        atrium_protocol::git::CommitRequest {
            files: files.iter().map(Self::id).collect(),
            message: message.into(),
            expected_head: Some(self.cmd(&["rev-parse", "HEAD"])),
        }
    }
    pub async fn summary(&self) -> atrium_protocol::git::DiffSummary {
        self.git
            .diff_summary(
                &self.ctx,
                self.path(),
                atrium_protocol::git::DiffScope::Uncommitted,
                None,
            )
            .await
            .unwrap()
    }
    pub async fn diff(
        &self,
        path: impl AsRef<std::ffi::OsStr>,
    ) -> Result<atrium_protocol::git::FileDiff, atrium_git::GitError> {
        self.git
            .file_diff(
                &self.ctx,
                self.path(),
                atrium_protocol::git::DiffScope::Uncommitted,
                None,
                &Self::id(path),
                atrium_protocol::git::DiffContext::Lines { n: 3 },
            )
            .await
    }
    /// How many processes the recorder has seen.
    pub fn processes(&self) -> usize {
        let log = self.recorder.0.lock().unwrap();
        log.iter().filter(|s| *s == "intent").count()
    }
}
/// Added and removed lines: their number and their text.
pub fn changed_lines(diff: &atrium_protocol::git::FileDiff) -> (Vec<String>, Vec<String>) {
    use atrium_protocol::git::LineKind;
    let of = |kind| {
        let lines = diff.hunks.iter().flat_map(|h| &h.lines);
        lines
            .filter(|l| l.kind == kind)
            .map(|l| l.text.clone())
            .collect()
    };
    (of(LineKind::Added), of(LineKind::Removed))
}
/// Waits for another process to leave a file.
pub async fn wait_for(path: &Path) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{} never appeared", path.display()));
}
