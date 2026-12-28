//! Issue #68 (S7, S13): what isn't shown to be Atrium's own is never deleted,
//! and a recorder that refuses a process ends the operation honestly. What must
//! happen at one moment happens inside the recorder: no test here sleeps.
mod support;
use atrium_git::{BranchDelete, Git, GitError, OwnedTree, Repo};
use atrium_host::{
    BoxFuture,
    supervise::{ProcessId, ProcessIdentity, ProcessOwner, ProcessRecorder},
};
use atrium_protocol::git::MergeMode;
use std::{
    collections::BTreeSet,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};
use support::{Fixture, MARK, executable, owned, tree};

const OTHER: &str = "wt_fedcba9876543210";

#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Start,
    Refuse,
    /// Starts the process and says no all the same.
    StartAndRefuse,
}
type Rule = Box<dyn Fn(usize, bool) -> Answer + Send + Sync>;
type Step = Box<dyn FnOnce() + Send>;

/// Counts processes from 0, as they are recorded.
struct Gate {
    rule: Rule,
    /// Runs while this process is being recorded: after everything that is read
    /// before a process, and before `start`.
    during: Mutex<Option<(usize, Step)>>,
    recorded: Mutex<usize>,
    /// `cleanup` of every `start`.
    asked: Mutex<Vec<bool>>,
    started: Mutex<BTreeSet<i64>>,
    rows: Mutex<BTreeSet<i64>>,
}
impl Gate {
    fn new(rule: impl Fn(usize, bool) -> Answer + Send + Sync + 'static) -> Arc<Self> {
        Self::with(rule, None)
    }
    fn with(
        rule: impl Fn(usize, bool) -> Answer + Send + Sync + 'static,
        during: Option<(usize, Step)>,
    ) -> Arc<Self> {
        Arc::new(Self {
            rule: Box::new(rule),
            during: Mutex::new(during),
            recorded: Mutex::new(0),
            asked: Mutex::default(),
            started: Mutex::default(),
            rows: Mutex::default(),
        })
    }
    fn asked(&self) -> Vec<bool> {
        self.asked.lock().unwrap().clone()
    }
    fn assert_no_rows(&self) {
        assert_eq!(*self.rows.lock().unwrap(), BTreeSet::new());
    }
}
impl ProcessRecorder for Gate {
    fn intent(&self, _: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>> {
        Box::pin(async {
            let id = {
                let mut recorded = self.recorded.lock().unwrap();
                *recorded += 1;
                *recorded - 1
            };
            let step = self.during.lock().unwrap().take_if(|(at, _)| *at == id);
            if let Some((_, step)) = step {
                step();
            }
            self.rows.lock().unwrap().insert(id as i64);
            Ok(ProcessId(id as i64))
        })
    }
    fn start(&self, id: ProcessId, cleanup: bool, spawn: &mut dyn FnMut()) -> bool {
        self.asked.lock().unwrap().push(cleanup);
        let answer = (self.rule)(id.0 as usize, cleanup);
        if answer != Answer::Refuse {
            spawn();
            self.started.lock().unwrap().insert(id.0);
        }
        answer == Answer::Start
    }
    fn confirm(&self, id: ProcessId, _: &ProcessIdentity) -> BoxFuture<'_, Result<(), String>> {
        assert!(self.started.lock().unwrap().contains(&id.0));
        Box::pin(async { Ok(()) })
    }
    fn clear(&self, id: ProcessId) -> BoxFuture<'_, ()> {
        self.rows.lock().unwrap().remove(&id.0);
        Box::pin(async {})
    }
    fn unverified(&self, id: ProcessId, reason: &str) -> BoxFuture<'_, ()> {
        panic!("process {} wasn't verified: {reason}", id.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    CreateBranch,
    DeleteBranch,
    AddWorktree,
    RemoveWorktree,
    Commit,
    Merge,
    Push,
}
/// A repository in which one operation can be done, and a folder beside it.
struct Case {
    op: Op,
    f: Fixture,
    repo: Repo,
    beside: tempfile::TempDir,
    leaf: PathBuf,
}
impl Case {
    async fn new(op: Op) -> Self {
        let f = Fixture::new();
        let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
        let beside = tempfile::tempdir_in(f.path().parent().unwrap()).unwrap();
        let folder = std::fs::canonicalize(beside.path()).unwrap().join("in");
        std::fs::create_dir(&folder).unwrap();
        let leaf = folder.join("leaf");
        let case = Self {
            op,
            f,
            repo,
            beside,
            leaf,
        };
        let (f, leaf) = (&case.f, case.leaf.to_str().unwrap());
        match op {
            Op::CreateBranch => (),
            Op::DeleteBranch => {
                f.cmd(&["branch", "mine"]);
                f.mark("mine");
            }
            Op::AddWorktree => {
                f.cmd(&["branch", "mine"]);
                f.git.create_leaf(&case.repo, &case.leaf).unwrap();
            }
            Op::RemoveWorktree => {
                f.cmd(&["worktree", "add", "-b", "mine", leaf]);
                owned(&f.git, &case.repo, &case.leaf);
            }
            Op::Commit => {
                f.write("initial", "changed\n");
                f.write("new", "new\n");
            }
            Op::Merge => {
                f.cmd(&["checkout", "-b", "mine"]);
                f.cmd(&["commit", "--allow-empty", "-m", "mine"]);
                f.cmd(&["checkout", "main"]);
                f.cmd(&["commit", "--allow-empty", "-m", "main"]);
            }
            Op::Push => {
                let remote = case.beside.path().join("remote");
                f.cmd(&["init", "--bare", remote.to_str().unwrap()]);
                let url = format!("file://{}", remote.display());
                f.cmd(&["remote", "add", "origin", &url]);
            }
        }
        case
    }
    /// The same git with this recorder. It notes the arguments of each process.
    fn git(&self, gate: &Arc<Gate>) -> Git {
        let path = self.f.path().join("hooks/noting-git");
        let body = format!(
            "#!/bin/sh\necho \" $*\" >> '{}'\nexec git \"$@\"\n",
            self.notes().display()
        );
        executable(&path, body);
        let hooks = self.f.path().join("hooks/empty");
        Git::new(Some(path), self.f.base_env(), hooks, gate.clone())
    }
    fn notes(&self) -> PathBuf {
        self.f.path().join("hooks/notes")
    }
    async fn act(&self, git: &Git) -> Result<String, GitError> {
        let (f, repo, leaf) = (&self.f, &self.repo, &self.leaf);
        let head = f.cmd(&["rev-parse", "main"]);
        match self.op {
            Op::CreateBranch => git
                .create_branch(&f.ctx, repo, "mine", "main", MARK)
                .await
                .map(|()| "done".into()),
            Op::DeleteBranch => git
                .delete_branch(&f.ctx, repo, "mine", Some(&head), true, MARK)
                .await
                .map(|deleted| format!("{deleted:?}")),
            Op::AddWorktree => git
                .add_worktree(&f.ctx, repo, leaf, "mine")
                .await
                .map(|_| "done".into()),
            Op::RemoveWorktree => git
                .remove_worktree(&f.ctx, repo, leaf, tree(leaf), false)
                .await
                .map(|()| "done".into()),
            Op::Commit => {
                let request = f.request(&["initial", "new"], "message");
                git.commit(&f.ctx, f.path(), &request).await
            }
            Op::Merge => {
                let spec = f
                    .git
                    .merge_spec(&f.ctx, f.path(), "mine", "main", MergeMode::NoFf)
                    .await
                    .unwrap();
                git.merge(&f.ctx, f.path(), &spec).await
            }
            Op::Push => {
                let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
                git.push(&f.ctx, f.path(), &spec)
                    .await
                    .map(|upstream| upstream.to_string())
            }
        }
    }
    /// All that these operations could change.
    fn state(&self) -> Vec<String> {
        let files = std::fs::read_dir(&self.leaf)
            .map(|files| files.count().to_string())
            .unwrap_or_default();
        let remote = self.beside.path().join("remote/refs/heads/main").exists();
        let asked: [&[&str]; 5] = [
            &["for-each-ref"],
            &["config", "--local", "--list"],
            &["worktree", "list", "--porcelain"],
            &["ls-files", "--stage", "--debug"],
            &["status", "--porcelain=v2", "--branch"],
        ];
        let asked = asked.iter().map(|argv| {
            let lines = self.f.cmd(argv);
            // Times and sizes are a cache. The flags aren't.
            let lines = lines.lines().filter(|line| {
                let line = line.trim_start();
                !["ctime:", "mtime:", "dev:", "uid:"]
                    .iter()
                    .any(|cache| line.starts_with(cache))
            });
            lines
                .map(|line| line.split("flags:").last().unwrap())
                .collect::<Vec<_>>()
                .join("\n")
        });
        let merging = self.f.path().join(".git/MERGE_HEAD").exists();
        asked
            .chain([files, remote.to_string(), merging.to_string()])
            .collect()
    }
}
/// The commands with which an operation changes something, seen from what
/// `Case::git` notes.
fn writes(argv: &str) -> bool {
    [
        " update-ref --no-deref ",
        " --replace-all ",
        " --unset-all ",
        " worktree add ",
        " worktree remove ",
        " add --intent-to-add ",
        " commit --only ",
        " merge --no-ff ",
        " push ",
        "branch.main.remote origin",
        "branch.main.merge refs",
    ]
    .iter()
    .any(|part| argv.contains(part))
}

/// The daemon refuses the k-th process and every later one, for each k: when it
/// stops, all but the cleanups, and at the end those too.
async fn refused_at_every_process(op: Op) {
    let case = Case::new(op).await;
    let gate = Gate::new(|_, _| Answer::Start);
    let done = case.act(&case.git(&gate)).await;
    assert!(done.is_ok(), "{done:?}");
    gate.assert_no_rows();
    let notes = std::fs::read_to_string(case.notes()).unwrap();
    let argv: Vec<_> = notes.lines().collect();
    let cleanup = gate.asked();
    assert_eq!(argv.len(), cleanup.len(), "{notes}");

    // `cleanup` is only for what undoes or verifies a write of this call.
    let written: Vec<_> = (0..argv.len()).filter(|n| writes(argv[*n])).collect();
    let (first, last) = (written[0], *written.last().unwrap());
    for (n, argv) in argv.iter().enumerate() {
        let verifies = op != Op::Push && n > last;
        if n <= first || written.contains(&n) || verifies || op == Op::Push {
            assert_eq!(cleanup[n], verifies, "{op:?}, {n}: {argv}");
        }
    }

    for stopping in [true, false] {
        for k in 0..argv.len() {
            // Then the next one that isn't a cleanup is the first refused.
            if stopping && cleanup[k] {
                continue;
            }
            let at = format!("{op:?}, stopping {stopping}, {k}: {}", argv[k]);
            let case = Case::new(op).await;
            let was = case.state();
            let gate = Gate::new(move |n, cleanup| {
                if n < k || (stopping && cleanup) {
                    Answer::Start
                } else {
                    Answer::Refuse
                }
            });
            let result = case.act(&case.git(&gate)).await;
            let same = case.state() == was;
            gate.assert_no_rows();
            if k <= first {
                assert!(same, "{at}");
                assert_eq!(gate.asked().len(), k + 1, "a cleanup was tried: {at}");
            }
            match result {
                Err(GitError::Cancelled { cleaned: true }) => assert!(same, "{at}"),
                // Only the mark that is gone can't be given back.
                Err(GitError::Cancelled { cleaned: false }) => {
                    assert!(k > first && !same, "{at}");
                    assert!(!stopping || op == Op::DeleteBranch, "{at}");
                }
                // It was done, and couldn't be looked at (S5, S6).
                Err(GitError::Unknown(_)) => {
                    assert!([Op::Commit, Op::Merge].contains(&op), "{at}");
                    assert!(!stopping && k > last, "{at}");
                }
                // The commit is pushed, and only the upstream isn't set.
                Ok(upstream) => {
                    assert!(op == Op::Push && k > first, "{at}");
                    assert_eq!(upstream, "false", "{at}");
                }
                Err(error) => panic!("{error:?}: {at}"),
            }
        }
    }

    // What the recorder answers doesn't hide a process that runs.
    let case = Case::new(op).await;
    let gate = Gate::new(|_, _| Answer::StartAndRefuse);
    let result = case.act(&case.git(&gate)).await;
    assert!(result.is_ok(), "{op:?}: {result:?}");
    assert_eq!(gate.asked().len(), argv.len());
    gate.assert_no_rows();
}
#[tokio::test]
async fn a_refused_branch_creation_is_honest() {
    refused_at_every_process(Op::CreateBranch).await;
}
#[tokio::test]
async fn a_refused_branch_deletion_is_honest() {
    refused_at_every_process(Op::DeleteBranch).await;
}
#[tokio::test]
async fn a_refused_worktree_creation_is_honest() {
    refused_at_every_process(Op::AddWorktree).await;
}
#[tokio::test]
async fn a_refused_worktree_removal_is_honest() {
    refused_at_every_process(Op::RemoveWorktree).await;
}
#[tokio::test]
async fn a_refused_commit_is_honest() {
    refused_at_every_process(Op::Commit).await;
}
#[tokio::test]
async fn a_refused_merge_is_honest() {
    refused_at_every_process(Op::Merge).await;
}
#[tokio::test]
async fn a_refused_push_is_honest() {
    refused_at_every_process(Op::Push).await;
}

/// A write that git itself gives up, in a daemon that begins to stop meanwhile:
/// what undoes it still runs. At the end not even that does, and it says so.
#[tokio::test]
async fn an_owed_cleanup_runs_in_a_stopping_daemon() {
    for closed in [false, true] {
        for op in [Op::Commit, Op::Merge] {
            let case = Case::new(op).await;
            let f = &case.f;
            let stopping = f.path().join("hooks/stopping");
            let stop = format!("#!/bin/sh\n: > '{}'\nexit 1\n", stopping.display());
            f.hook("pre-commit", &stop);
            f.hook("pre-merge-commit", &stop);
            let was = case.state();
            let gate = Gate::new(move |_, cleanup| {
                if stopping.exists() && (closed || !cleanup) {
                    Answer::Refuse
                } else {
                    Answer::Start
                }
            });
            let result = case.act(&case.git(&gate)).await;
            let Err(GitError::Failed { cleaned, .. }) = result else {
                panic!("{op:?}, {closed}: {result:?}");
            };
            assert_eq!(cleaned, !closed, "{op:?}");
            assert_eq!(case.state() == was, cleaned, "{op:?}");
            gate.assert_no_rows();
        }
    }
}

fn refused<T: std::fmt::Debug>(result: Result<T, GitError>, part: &str, at: &str) {
    match &result {
        Err(GitError::Precondition(why)) if why.contains(part) => (),
        _ => panic!("{at}: not refused with {part:?}: {result:?}"),
    }
}
fn copy(from: &Path, to: &Path) {
    std::fs::write(to, std::fs::read(from).unwrap()).unwrap();
}
/// Git's own folder for the worktree of `Case`.
fn admin(f: &Fixture) -> PathBuf {
    f.path().join(".git/worktrees/leaf")
}
fn run(f: &Fixture, argv: &[&str]) {
    let out = Command::new("git")
        .current_dir(f.path())
        .envs(f.base_env())
        .args(argv)
        .output()
        .unwrap();
    assert!(out.status.success(), "{argv:?}: {out:?}");
}

/// The last look comes after `git worktree remove` is recorded, right before it
/// starts. So it is the only one that can see any of these.
#[tokio::test]
async fn a_folder_that_changes_right_before_its_removal_stays() {
    let case = Case::new(Op::RemoveWorktree).await;
    let gate = Gate::new(|_, _| Answer::Start);
    case.act(&case.git(&gate)).await.unwrap();
    assert!(!case.leaf.exists());
    let last = gate.asked().len() - 1;

    for (what, why) in [
        ("another folder with a copy of `.git`", "isn't the one"),
        ("pruned and added again in the same folder", "has no mark"),
        ("another mark", "has another mark"),
        ("a link", "is a link"),
        ("nothing", ""),
    ] {
        let case = Case::new(Op::RemoveWorktree).await;
        let (leaf, moved) = (case.leaf.clone(), case.leaf.with_extension("moved"));
        let f = &case.f;
        let theirs = leaf.join("theirs");
        let (repository, env) = (f.path().to_owned(), f.base_env());
        let step: Step = Box::new({
            let (leaf, moved, theirs) = (leaf.clone(), moved.clone(), theirs.clone());
            move || {
                let git = |argv: &[&str]| {
                    let status = Command::new("git")
                        .current_dir(&repository)
                        .envs(env.clone())
                        .args(argv)
                        .status()
                        .unwrap();
                    assert!(status.success());
                };
                match what {
                    "pruned and added again in the same folder" => {
                        let was = tree(&leaf).ino;
                        for entry in std::fs::read_dir(&leaf).unwrap() {
                            std::fs::remove_file(entry.unwrap().path()).unwrap();
                        }
                        git(&["worktree", "prune"]);
                        git(&["worktree", "add", leaf.to_str().unwrap(), "mine"]);
                        assert_eq!(tree(&leaf).ino, was);
                    }
                    "another mark" => {
                        let mark = repository.join(".git/worktrees/leaf/atrium");
                        std::fs::write(mark, OTHER).unwrap();
                    }
                    "a link" => {
                        std::fs::rename(&leaf, &moved).unwrap();
                        symlink(&moved, &leaf).unwrap();
                    }
                    "nothing" => return std::fs::rename(&leaf, &moved).unwrap(),
                    _ => {
                        std::fs::rename(&leaf, &moved).unwrap();
                        std::fs::create_dir(&leaf).unwrap();
                        copy(&moved.join(".git"), &leaf.join(".git"));
                    }
                }
                std::fs::write(&theirs, "theirs").unwrap();
            }
        });
        let gate = Gate::with(|_, _| Answer::Start, Some((last, step)));
        let hooks = f.path().join("hooks/empty");
        let git = Git::new(None, f.base_env(), hooks, gate.clone());
        let result = git
            .remove_worktree(&f.ctx, &case.repo, &leaf, tree(&leaf), true)
            .await;
        assert!(gate.during.lock().unwrap().is_none(), "{what}");
        if what == "nothing" {
            result.unwrap();
            assert!(moved.join("initial").exists());
        } else {
            refused(result, why, what);
            assert!(theirs.exists(), "{what}");
        }
        assert_eq!(gate.asked().len(), last, "git was started: {what}");
        gate.assert_no_rows();
    }
}

#[tokio::test]
async fn only_the_marked_folder_with_the_stored_inode_is_removed() {
    let case = Case::new(Op::RemoveWorktree).await;
    let (f, repo, leaf) = (&case.f, &case.repo, &case.leaf);
    let mine = tree(leaf);
    let processes = f.processes();
    for (owned, why) in [
        (OwnedTree { ino: 1, ..mine }, "isn't the one"),
        (
            OwnedTree {
                mark: OTHER,
                ..mine
            },
            "has another mark",
        ),
    ] {
        let result = f.git.remove_worktree(&f.ctx, repo, leaf, owned, true).await;
        refused(result, why, why);
        assert!(leaf.join("initial").exists());
    }
    std::fs::remove_file(admin(f).join("atrium")).unwrap();
    let result = f.git.remove_worktree(&f.ctx, repo, leaf, mine, true).await;
    refused(result, "has no mark", "without a mark");
    assert_eq!(f.processes(), processes);

    // One that git refuses is still Atrium's, and goes once that is settled.
    owned(&f.git, repo, leaf);
    std::fs::write(leaf.join("initial"), "changed").unwrap();
    let result = f.git.remove_worktree(&f.ctx, repo, leaf, mine, false).await;
    assert!(matches!(result, Err(GitError::Failed { .. })), "{result:?}");
    f.at(leaf, &["checkout", "--", "initial"]);
    let result = f.git.remove_worktree(&f.ctx, repo, leaf, mine, false).await;
    result.unwrap();
    assert!(!leaf.exists() && !admin(f).exists());
    // Nothing there is nothing to do, and no git's business.
    let processes = f.processes();
    let result = f.git.remove_worktree(&f.ctx, repo, leaf, mine, false).await;
    result.unwrap();
    assert_eq!(f.processes(), processes);
}

#[tokio::test]
async fn the_mark_goes_where_git_takes_the_worktree() {
    let case = Case::new(Op::RemoveWorktree).await;
    let (f, repo, leaf) = (&case.f, &case.repo, &case.leaf);
    let ino = tree(leaf).ino;
    let verify = |path: &Path, mark| f.git.verify_worktree(repo, path, mark);
    f.cmd(&["gc", "--prune=now", "-q"]);
    assert_eq!(verify(leaf, MARK).unwrap(), Some(ino));
    assert_eq!(
        std::fs::read(admin(f).join("atrium")).unwrap(),
        b"wt_0123456789abcdef"
    );

    // Another one takes its place.
    let [away, second] = ["away", "second"].map(|name| leaf.with_file_name(name));
    let [from, away_name, second_name] = [leaf, &away, &second].map(|p| p.to_str().unwrap());
    f.cmd(&["worktree", "add", "-b", "other", second_name]);
    let other = OwnedTree {
        mark: OTHER,
        ..tree(&second)
    };
    f.git.mark_worktree(repo, &second, other).unwrap();
    f.cmd(&["worktree", "move", from, away_name]);
    assert_eq!(verify(leaf, MARK).unwrap(), None);
    f.cmd(&["worktree", "move", second_name, from]);
    refused(verify(leaf, MARK), "has another mark", "swapped");
    assert_eq!(verify(&away, MARK).unwrap(), Some(ino));

    // The user moved it, and git was told.
    let by_hand = leaf.with_file_name("by-hand");
    std::fs::rename(&away, &by_hand).unwrap();
    refused(verify(&by_hand, MARK), "`gitdir` names", "moved by hand");
    f.cmd(&["worktree", "repair", by_hand.to_str().unwrap()]);
    assert_eq!(verify(&by_hand, MARK).unwrap(), Some(ino));
}

#[tokio::test]
async fn relative_paths_name_the_same_worktree() {
    let case = Case::new(Op::RemoveWorktree).await;
    let (f, repo, leaf) = (&case.f, &case.repo, &case.leaf);
    std::fs::remove_file(admin(f).join("atrium")).unwrap();
    // Both folders are in the same one.
    let name = |path: &Path| path.file_name().unwrap().to_str().unwrap().to_owned();
    let (main, beside) = (name(f.path()), name(case.beside.path()));
    let to_admin = format!("gitdir: ../../../{main}/.git/worktrees/leaf\n");
    std::fs::write(leaf.join(".git"), to_admin).unwrap();
    let to_leaf = format!("../../../../{beside}/in/leaf/.git\n");
    std::fs::write(admin(f).join("gitdir"), to_leaf).unwrap();

    let mine = owned(&f.git, repo, leaf);
    let found = f.git.verify_worktree(repo, leaf, MARK).unwrap();
    assert_eq!(found, Some(mine.ino));
    // Git reads a relative `gitdir` since 2.48.
    let list = f.cmd(&["worktree", "list", "--porcelain"]);
    if list.contains(leaf.to_str().unwrap()) {
        let result = f.git.remove_worktree(&f.ctx, repo, leaf, mine, false).await;
        result.unwrap();
        assert!(!leaf.exists());
    }

    // One that leads elsewhere, though the name at its end is right.
    let case = Case::new(Op::RemoveWorktree).await;
    let (f, leaf) = (&case.f, &case.leaf);
    let wrong = format!("../../../../{beside}/leaf/.git\n");
    std::fs::write(admin(f).join("gitdir"), wrong).unwrap();
    refused(
        f.git.verify_worktree(&case.repo, leaf, MARK),
        "gitdir",
        "elsewhere",
    );
}

#[tokio::test]
async fn a_link_anywhere_on_the_way_is_refused() {
    let case = Case::new(Op::RemoveWorktree).await;
    let (f, repo, leaf) = (&case.f, &case.repo, &case.leaf);
    let mine = tree(leaf);
    for place in [
        leaf.clone(),
        leaf.parent().unwrap().to_owned(),
        leaf.join(".git"),
        f.path().join(".git/worktrees"),
        admin(f),
        admin(f).join("gitdir"),
        admin(f).join("atrium"),
    ] {
        let at = place.display().to_string();
        // Beside the repository, as git would take a folder in `worktrees` for
        // another worktree.
        let real = case.beside.path().join("real");
        std::fs::rename(&place, &real).unwrap();
        let link = std::fs::canonicalize(&real).unwrap();
        symlink(&link, &place).unwrap();
        refused(f.git.verify_worktree(repo, leaf, MARK), "is a link", &at);
        refused(f.git.mark_worktree(repo, leaf, mine), "is a link", &at);
        let result = f.git.remove_worktree(&f.ctx, repo, leaf, mine, true).await;
        refused(result, "is a link", &at);
        // One that leads nowhere isn't an absent folder either.
        std::fs::remove_file(&place).unwrap();
        symlink("nowhere", &place).unwrap();
        refused(f.git.verify_worktree(repo, leaf, MARK), "is a link", &at);
        std::fs::remove_file(&place).unwrap();
        std::fs::rename(&real, &place).unwrap();
        let found = f.git.verify_worktree(repo, leaf, MARK).unwrap();
        assert_eq!(found, Some(mine.ino), "{at}");
    }
}

#[tokio::test]
async fn only_a_path_that_surely_has_nothing_is_none() {
    let case = Case::new(Op::RemoveWorktree).await;
    let (f, repo, leaf) = (&case.f, &case.repo, &case.leaf);
    let verify = |path: &Path| f.git.verify_worktree(repo, path, MARK);
    let folder = leaf.parent().unwrap();
    let [absent, inside, file, file_inside] =
        ["absent", "absent/leaf", "file", "file/leaf"].map(|name| folder.join(name));
    std::fs::write(&file, "").unwrap();
    for path in [&absent, &inside, &file_inside] {
        assert_eq!(verify(path).unwrap(), None, "{path:?}");
        let result = f.git.remove_worktree(&f.ctx, repo, path, tree(leaf), true);
        result.await.unwrap();
    }
    refused(verify(&file), "isn't a folder", "a file");
    for path in [&absent, &file] {
        refused(f.git.mark_worktree(repo, path, tree(leaf)), "", "marked");
    }
    // Root reads every folder.
    if !rustix::process::geteuid().is_root() {
        for mode in [0o000, 0o600] {
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode)).unwrap();
            let found = [leaf, &absent].map(|path| verify(path));
            let removed = f.git.remove_worktree(
                &f.ctx,
                repo,
                &absent,
                OwnedTree { ino: 1, mark: MARK },
                true,
            );
            let removed = removed.await;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
            for result in found {
                refused(result, "can't tell what is at", "unreadable");
            }
            refused(removed, "can't tell what is at", "unreadable");
        }
    }
    // The main checkout, a plain folder, and a worktree of another repository.
    let other = Case::new(Op::RemoveWorktree).await;
    for path in [f.path(), folder, &other.leaf] {
        refused(verify(path), "isn't a worktree of this repository", "");
        let marked = f.git.mark_worktree(repo, path, tree(path));
        refused(marked, "isn't a worktree of this repository", "");
    }
    // A copy, and so without a way back.
    std::fs::create_dir(&absent).unwrap();
    copy(&leaf.join(".git"), &absent.join(".git"));
    refused(verify(&absent), "at another path", "a copy");
}

#[tokio::test]
async fn a_mark_is_written_once_and_whole() {
    let case = Case::new(Op::RemoveWorktree).await;
    let (f, repo, leaf) = (&case.f, &case.repo, &case.leaf);
    let mine = tree(leaf);
    let (mark, index) = (admin(f).join("atrium"), admin(f).join("index"));
    // It has this one already.
    f.git.mark_worktree(repo, leaf, mine).unwrap();
    let other = OwnedTree {
        mark: OTHER,
        ..mine
    };
    refused(
        f.git.mark_worktree(repo, leaf, other),
        "already has another mark",
        "",
    );
    assert_eq!(std::fs::read(&mark).unwrap(), MARK.as_bytes());

    // Whatever isn't exactly it counts for nothing, and is left alone.
    for content in [
        String::new(),
        MARK[..9].into(),
        format!("{MARK}\n"),
        MARK.repeat(1000),
    ] {
        std::fs::write(&mark, &content).unwrap();
        refused(f.git.verify_worktree(repo, leaf, MARK), "", &content);
        refused(f.git.mark_worktree(repo, leaf, mine), "", &content);
        assert_eq!(std::fs::read_to_string(&mark).unwrap(), content);
    }
    std::fs::remove_file(&mark).unwrap();
    // A pipe without a writer would hold a reader up for ever.
    let made = Command::new("mkfifo").arg(&mark).status().unwrap();
    assert!(made.success());
    refused(f.git.verify_worktree(repo, leaf, MARK), "isn't a file", "");
    std::fs::remove_file(&mark).unwrap();
    refused(f.git.verify_worktree(repo, leaf, MARK), "has no mark", "");

    // Not before the checkout is finished, nor in another folder.
    let kept = case.beside.path().join("index");
    std::fs::rename(&index, &kept).unwrap();
    refused(f.git.mark_worktree(repo, leaf, mine), "isn't finished", "");
    std::fs::rename(&kept, &index).unwrap();
    let elsewhere = OwnedTree { ino: 1, ..mine };
    refused(
        f.git.mark_worktree(repo, leaf, elsewhere),
        "isn't the one",
        "",
    );
    assert!(!mark.exists());
    for bad in ["", "a\nb", "a b", &"m".repeat(300)] {
        let bad = OwnedTree { mark: bad, ..mine };
        let result = f.git.mark_worktree(repo, leaf, bad);
        assert!(matches!(result, Err(GitError::Invalid(_))), "{result:?}");
    }

    // The name appears with the content in it, and nothing else stays.
    let names = |f: &Fixture| -> BTreeSet<_> {
        let entries = std::fs::read_dir(admin(f)).unwrap();
        entries.map(|entry| entry.unwrap().file_name()).collect()
    };
    let mut before = names(f);
    f.git.mark_worktree(repo, leaf, mine).unwrap();
    before.insert("atrium".into());
    assert_eq!(names(f), before);
    assert_eq!(std::fs::read(&mark).unwrap(), MARK.as_bytes());
}

fn marks(f: &Fixture, branch: &str) -> String {
    let out = Command::new("git")
        .current_dir(f.path())
        .envs(f.base_env())
        .args(["config", "--local", "--no-includes", "--get-all"])
        .arg(format!("branch.{branch}.atrium-id"))
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
}
fn exists(f: &Fixture, branch: &str) -> bool {
    !f.cmd(&["for-each-ref", &format!("refs/heads/{branch}")])
        .is_empty()
}

#[tokio::test]
async fn a_new_branch_has_its_mark_exactly_once() {
    let case = Case::new(Op::CreateBranch).await;
    let (f, repo) = (&case.f, &case.repo);
    let was = case.state();
    for (name, mark) in [("a]b", MARK), ("mine", ""), ("mine", "a\nb")] {
        let result = f.git.create_branch(&f.ctx, repo, name, "main", mark).await;
        assert!(matches!(result, Err(GitError::Invalid(_))), "{result:?}");
    }
    assert_eq!(case.state(), was);
    // Left over from a branch of that name.
    for old in [OTHER, MARK, OTHER] {
        f.cmd(&["config", "--add", "branch.mine.atrium-id", old]);
    }
    f.cmd(&["config", "branch.mine.description", "theirs"]);
    case.act(&f.git).await.unwrap();
    assert_eq!(marks(f, "mine"), format!("{MARK}\n"));
    f.git
        .verify_branch(&f.ctx, repo, "mine", MARK)
        .await
        .unwrap();
    // It goes with the branch, and nothing else does.
    let head = f.cmd(&["rev-parse", "main"]);
    let deleted = f
        .git
        .delete_branch(&f.ctx, repo, "mine", Some(&head), true, MARK)
        .await;
    assert_eq!(deleted.unwrap(), BranchDelete::Deleted);
    assert!(!exists(f, "mine"));
    assert_eq!(marks(f, "mine"), "");
    assert_eq!(f.cmd(&["config", "branch.mine.description"]), "theirs");
}

/// Git with its arguments looked at first: `script` runs for those that match.
fn with(f: &Fixture, cases: &[(&str, &str)]) -> Git {
    let cases: String = cases
        .iter()
        .map(|(pattern, script)| format!("{pattern}) {script} ;;\n"))
        .collect();
    f.program(&format!(
        "#!/bin/sh\ncase \"$*\" in\n{cases}esac\nexec git \"$@\"\n"
    ))
}

#[tokio::test]
async fn a_branch_that_cannot_be_marked_is_taken_back_or_named() {
    let case = Case::new(Op::CreateBranch).await;
    let f = &case.f;
    let was = case.state();
    // Another git holds the configuration.
    f.write(".git/config.lock", "");
    let result = case.act(&f.git).await;
    assert!(
        matches!(result, Err(GitError::Failed { cleaned: true, .. })),
        "{result:?}"
    );
    std::fs::remove_file(f.path().join(".git/config.lock")).unwrap();
    assert_eq!(case.state(), was);

    // The mark landed, whatever became of git.
    let git = with(f, &[("*' --replace-all '*", "git \"$@\"; kill -KILL $$")]);
    case.act(&git).await.unwrap();
    assert_eq!(marks(f, "mine"), format!("{MARK}\n"));

    // Two of them landed, so they don't count: neither they nor the branch stay.
    f.cmd(&["branch", "-D", "mine"]);
    let twice = "git \"$@\"; git config --add branch.mine.atrium-id wt_fedcba9876543210; exit 1";
    let git = with(f, &[("*' --replace-all '*", twice)]);
    let result = case.act(&git).await;
    assert!(
        matches!(result, Err(GitError::Failed { cleaned: true, .. })),
        "{result:?}"
    );
    assert!(!exists(f, "mine"));
    assert_eq!(marks(f, "mine"), format!("{OTHER}\n"));

    // It can't be taken back either.
    let git = with(
        f,
        &[
            ("*' --replace-all '*", "exit 1"),
            ("*'update-ref --no-deref -d '*", "exit 1"),
        ],
    );
    let result = case.act(&git).await;
    assert!(
        matches!(result, Err(GitError::Failed { cleaned: false, .. })),
        "{result:?}"
    );
    assert!(exists(f, "mine"));
}

#[tokio::test]
async fn a_branch_without_exactly_its_mark_is_never_deleted() {
    let mark = "branch.mine.atrium-id";
    for what in [
        "none",
        "another",
        "double",
        "without a value",
        "global",
        "included",
        "of a worktree",
        "deleted and made again",
        "symbolic",
    ] {
        let case = Case::new(Op::DeleteBranch).await;
        let (f, repo) = (&case.f, &case.repo);
        let head = f.cmd(&["rev-parse", "main"]);
        if !["double", "deleted and made again", "symbolic"].contains(&what) {
            f.cmd(&["config", "--unset-all", mark]);
        }
        let settings = f.path().join("home/settings");
        let settings = settings.to_str().unwrap();
        let mut env = f.base_env();
        match what {
            "another" => run(f, &["config", mark, OTHER]),
            "double" => run(f, &["config", "--add", mark, MARK]),
            "without a value" => {
                let config = f.path().join(".git/config");
                let text = std::fs::read_to_string(&config).unwrap();
                std::fs::write(config, text + "[branch \"mine\"]\n\tatrium-id\n").unwrap();
            }
            "global" => {
                run(f, &["config", "--file", settings, mark, MARK]);
                env.retain(|(name, _)| name != "GIT_CONFIG_GLOBAL");
                env.push(("GIT_CONFIG_GLOBAL".into(), settings.into()));
            }
            "included" => {
                run(f, &["config", "--file", settings, mark, MARK]);
                run(f, &["config", "include.path", settings]);
            }
            "of a worktree" => {
                run(f, &["config", "extensions.worktreeConfig", "true"]);
                run(f, &["config", "--worktree", mark, MARK]);
            }
            "deleted and made again" => {
                run(f, &["branch", "-D", "mine"]);
                run(f, &["branch", "mine"]);
            }
            "symbolic" => {
                run(f, &["branch", "target"]);
                run(f, &["symbolic-ref", "refs/heads/mine", "refs/heads/target"]);
            }
            _ => (),
        }
        let was = case.state();
        let hooks = f.path().join("hooks/empty");
        let git = Git::new(None, env, hooks, f.recorder.clone());
        for if_merged in [false, true] {
            let result = git
                .delete_branch(&f.ctx, repo, "mine", Some(&head), if_merged, MARK)
                .await;
            refused(result, "mine", what);
        }
        let result = git.verify_branch(&f.ctx, repo, "mine", MARK).await;
        refused(result, "mine", what);
        assert_eq!(case.state(), was, "{what}");
    }

    // Another one that an included file adds doesn't take the branch's own away.
    let case = Case::new(Op::DeleteBranch).await;
    let f = &case.f;
    let settings = f.path().join("home/settings");
    let settings = settings.to_str().unwrap();
    f.cmd(&["config", "--file", settings, mark, OTHER]);
    f.cmd(&["config", "include.path", settings]);
    assert_eq!(case.act(&f.git).await.unwrap(), "Deleted");
}

/// Each condition with all the later ones failing too.
#[tokio::test]
async fn a_deletion_asks_in_the_order_of_the_contract() {
    let case = Case::new(Op::DeleteBranch).await;
    let (f, repo) = (&case.f, &case.repo);
    let old = f.cmd(&["rev-parse", "main"]);
    let leaf = case.leaf.to_str().unwrap();
    f.cmd(&["worktree", "add", leaf, "mine"]);
    f.at(&case.leaf, &["commit", "--allow-empty", "-m", "unmerged"]);
    let tip = f.cmd(&["rev-parse", "mine"]);
    f.cmd(&["config", "--unset", "branch.mine.atrium-id"]);
    let delete = async |name: &str, tip: Option<&str>| {
        f.git
            .delete_branch(&f.ctx, repo, name, tip, true, MARK)
            .await
    };
    let was = case.state();
    refused(delete("mine", Some(&old)).await, "it has no mark", "mark");
    refused(delete("mine", None).await, "it has no mark", "mark");
    assert_eq!(case.state(), was);
    f.mark("mine");
    let was = case.state();
    refused(
        delete("mine", Some(&old)).await,
        "checked out",
        "checked out",
    );
    assert_eq!(case.state(), was);
    f.cmd(&["worktree", "remove", leaf]);
    let was = case.state();
    let result = delete("mine", Some(&old)).await;
    assert!(
        matches!(result, Err(GitError::Changed("branch"))),
        "{result:?}"
    );
    refused(delete("mine", None).await, "wasn't known", "no tip");
    let result = delete("mine", Some(&tip)).await;
    assert_eq!(result.unwrap(), BranchDelete::NotMerged);

    // Merged into nothing: the main checkout has no branch, or an unborn one.
    f.cmd(&["checkout", "--detach", "mine"]);
    let result = delete("mine", Some(&tip)).await;
    assert_eq!(result.unwrap(), BranchDelete::NotMerged);
    f.cmd(&["checkout", "--orphan", "unborn"]);
    let result = delete("mine", Some(&tip)).await;
    assert_eq!(result.unwrap(), BranchDelete::NotMerged);
    f.cmd(&["checkout", "main"]);
    assert_eq!(case.state(), was);
    // The main checkout is on it, through another name.
    f.cmd(&["symbolic-ref", "refs/heads/alias", "refs/heads/mine"]);
    f.cmd(&["symbolic-ref", "HEAD", "refs/heads/alias"]);
    let result = delete("mine", Some(&tip)).await;
    assert!(!matches!(result, Ok(BranchDelete::Deleted)), "{result:?}");
    assert!(exists(f, "mine"));
    f.cmd(&["symbolic-ref", "HEAD", "refs/heads/main"]);
    f.cmd(&["symbolic-ref", "--delete", "refs/heads/alias"]);

    // The mark went along to the new name. What has the old one now is gone.
    f.cmd(&["branch", "-m", "mine", "renamed"]);
    for tip in [Some(&*tip), None] {
        let result = delete("mine", tip).await;
        assert_eq!(result.unwrap(), BranchDelete::Missing);
    }
    assert_eq!(marks(f, "renamed"), format!("{MARK}\n"));
    // A tag of the same name is no branch.
    f.cmd(&["tag", "mine", "main"]);
    let result = delete("mine", Some(&tip)).await;
    assert_eq!(result.unwrap(), BranchDelete::Missing);
    f.cmd(&["merge", "--ff-only", "renamed"]);
    let result = delete("renamed", Some(&tip)).await;
    assert_eq!(result.unwrap(), BranchDelete::Deleted);

    // Without a tip too, only a ref that surely isn't there is missing.
    f.cmd(&["symbolic-ref", "refs/heads/link", "refs/heads/nowhere"]);
    f.write(".git/refs/heads/broken", "garbage\n");
    for name in ["link", "broken"] {
        refused(delete(name, None).await, name, name);
        assert!(f.path().join(".git/refs/heads").join(name).exists());
    }
}

#[tokio::test]
async fn a_deletion_that_fails_halfway_says_what_it_left() {
    let case = Case::new(Op::DeleteBranch).await;
    let f = &case.f;
    let was = case.state();
    // The mark can't be removed: nothing happened.
    f.write(".git/config.lock", "");
    let result = case.act(&f.git).await;
    assert!(
        matches!(result, Err(GitError::Failed { cleaned: true, .. })),
        "{result:?}"
    );
    std::fs::remove_file(f.path().join(".git/config.lock")).unwrap();
    assert_eq!(case.state(), was);

    // It is removed, and the branch isn't: that is the user's now.
    f.write(".git/refs/heads/mine.lock", "");
    let result = case.act(&f.git).await;
    assert!(
        matches!(result, Err(GitError::Failed { cleaned: false, .. })),
        "{result:?}"
    );
    std::fs::remove_file(f.path().join(".git/refs/heads/mine.lock")).unwrap();
    assert!(exists(f, "mine"));
    assert_eq!(marks(f, "mine"), "");
    refused(case.act(&f.git).await, "it has no mark", "again");
    assert!(exists(f, "mine"));
}
