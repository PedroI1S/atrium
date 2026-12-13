#![allow(dead_code)]
use atrium_git::{Git, GitCtx};
use atrium_host::{
    BoxFuture,
    supervise::{CancelToken, ProcessId, ProcessIdentity, ProcessOwner, ProcessRecorder},
};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
pub struct Recorder(pub Mutex<Vec<String>>);
impl ProcessRecorder for Recorder {
    fn intent(&self, _: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>> {
        Box::pin(async {
            self.0.lock().unwrap().push("intent".into());
            Ok(ProcessId(1))
        })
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
    pub git: Git,
    pub ctx: GitCtx,
    pub recorder: Arc<Recorder>,
}
impl Default for Fixture {
    fn default() -> Self {
        Self::new()
    }
}
impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        std::fs::create_dir(dir.path().join("hooks")).unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
        let env = vec![
            ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("HOME".into(), dir.path().join("home").into_os_string()),
            ("GIT_AUTHOR_NAME".into(), "Test".into()),
            ("GIT_AUTHOR_EMAIL".into(), "test@example.invalid".into()),
            ("GIT_COMMITTER_NAME".into(), "Test".into()),
            ("GIT_COMMITTER_EMAIL".into(), "test@example.invalid".into()),
        ];
        let git = Git::new(None, env, dir.path().join("hooks"), recorder.clone());
        let ctx = GitCtx {
            owner: ProcessOwner::Git {
                op: None,
                root: None,
                worktree: None,
                path: dir.path().into(),
            },
            deadline: Instant::now() + Duration::from_secs(120),
            cancel: CancelToken::default(),
        };
        let f = Self {
            dir,
            git,
            ctx,
            recorder,
        };
        f.cmd(&["init", "-b", "main"]);
        f.write(".git/info/exclude", "/hooks/\n/home/\n");
        f.write("initial", "initial\n");
        f.cmd(&["add", "initial"]);
        f.cmd(&["commit", "-m", "initial"]);
        f
    }
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
    pub fn program(&self, body: &str) -> Git {
        let path = self.path().join("hooks/git-wrapper");
        executable(&path, body);
        Git::new(
            Some(path),
            vec![
                ("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
                ("HOME".into(), self.path().join("home").into_os_string()),
                ("GIT_AUTHOR_NAME".into(), "Test".into()),
                ("GIT_AUTHOR_EMAIL".into(), "test@example.invalid".into()),
                ("GIT_COMMITTER_NAME".into(), "Test".into()),
                ("GIT_COMMITTER_EMAIL".into(), "test@example.invalid".into()),
            ],
            self.path().join("hooks/empty"),
            self.recorder.clone(),
        )
    }
    pub fn write(&self, path: impl AsRef<Path>, text: impl AsRef<[u8]>) {
        std::fs::write(self.path().join(path), text).unwrap();
    }
    pub fn cmd(&self, argv: &[&str]) -> String {
        self.at(self.path(), argv)
    }
    pub fn at(&self, path: &Path, argv: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .current_dir(path)
            .args(argv)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", self.path().join("home"))
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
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
}
