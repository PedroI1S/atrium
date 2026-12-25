//! These boundaries are below the socket. Exercise them with the real
//! daemon, store and recorder even before B has a command that writes git.
use super::*;
use crate::Daemon;
use crate::checks::tests::{Bench, isolated};
use atrium_git::GitError;
use atrium_host::lifecycle::Paths;
use atrium_host::supervise::{ProcessOwner, ProcessRecorder};

pub(crate) async fn start(dir: &Path) -> Daemon {
    Daemon::start(options(dir)).await.unwrap()
}

/// What the work gives without waiting for anything.
pub(crate) async fn at_once<T>(work: impl Future<Output = T>) -> T {
    tokio::select! {
        biased;
        result = work => result,
        () = std::future::ready(()) => panic!("it waits"),
    }
}

/// For a test that takes a future's steps itself.
#[derive(Default)]
struct Woken(tokio::sync::Notify);

impl std::task::Wake for Woken {
    fn wake(self: Arc<Self>) {
        self.0.notify_one();
    }
}

/// Git reads its user's settings, so a test that lets the daemon run it goes
/// on in a process of its own, with an empty home. `None` in the parent, once
/// the child passed.
pub(crate) async fn with_git(test: &str) -> Option<PathBuf> {
    if !isolated(test).await {
        return None;
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    Some(home.canonicalize().unwrap())
}

/// In the child of [`with_git`].
async fn git(dir: &Path, args: &[&str]) {
    let run = tokio::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(dir)
        .kill_on_drop(true)
        .status();
    assert!(
        timeout(COMMAND_DEADLINE, run)
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}

/// A repository with one commit, registered. Its root and main worktree.
pub(crate) async fn registered(inner: &Arc<Inner>, path: &Path) -> (RootId, WorktreeId) {
    std::fs::create_dir(path).unwrap();
    git(path, &["init", "-q", "-b", "dev"]).await;
    std::fs::write(path.join("file"), "one").unwrap();
    git(path, &["add", "file"]).await;
    git(path, &["commit", "-q", "-m", "one"]).await;
    let add = DaemonCommand::AddWorkspace {
        name: None,
        roots: vec![path.display().to_string()],
    };
    let ws: WorkspaceSummary = serde_json::from_value(command(inner, add).await.unwrap()).unwrap();
    let tree = inner.hub().ws.trees.keys().next().unwrap().clone();
    (ws.roots[0].root_id.clone(), tree)
}

pub(crate) fn options(dir: &Path) -> Options {
    let paths = Paths {
        runtime_dir: dir.join("run"),
        data_dir: dir.join("data"),
        socket: dir.join("run/d.sock"),
        lock: dir.join("run/lock"),
        store: dir.join("data/db"),
        snapshots_dir: dir.join("data/snapshots"),
        logs_dir: dir.join("data/logs"),
        app_identity: dir.join("data/app"),
    };
    let mut options = Options::new(paths, dir.into());
    options.unit_paths_runner = None;
    options
}

#[test]
fn cut_budgets_json_quotes_escapes_and_the_ellipsis() {
    for ch in ['a', '界', '🦀', '\n', '"', '\\', '\x01', '\x08', '\x0c'] {
        let exact = ch.to_string().repeat(12);
        let size = serde_json::to_vec(&exact).unwrap().len();
        assert_eq!(cut(&exact, size), exact);
        let shortened = cut(&exact, size - 1);
        assert!(serde_json::to_vec(&shortened).unwrap().len() < size);
        assert!(exact.starts_with(shortened.strip_suffix('…').unwrap()));
        let message = cut(&ch.to_string().repeat(MAX_TEXT_BYTES), MAX_TEXT_BYTES);
        assert!(serde_json::to_vec(&message).unwrap().len() <= MAX_TEXT_BYTES);
    }
}

#[tokio::test]
async fn workspace_rule_uses_the_real_workspace_store_and_holds_edit_through_write() {
    use atrium_core::store::{SqliteStore, StoreOptions};
    use atrium_protocol::{agent::ToolKind, policy::*, wire::ClientRole};
    use std::sync::{Mutex as SyncMutex, OnceLock};
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let mut opts = options(temp.path());
    let daemon_ref = Arc::new(OnceLock::<Weak<Inner>>::new());
    let writes = Arc::new(SyncMutex::new(Vec::new()));
    let probe = daemon_ref.clone();
    let results = writes.clone();
    // Give the M1 wrapper an empty workspace table. Its writer observes
    // the lock at the actual rule transaction's free-space check.
    let wrapped = Arc::new(
        SqliteStore::open(
            &temp.path().join("wrapped"),
            StoreOptions {
                free_space: Arc::new(move || {
                    if std::thread::current().name() == Some("atrium-store-writer")
                        && let Some(inner) = probe.get().and_then(Weak::upgrade)
                    {
                        results
                            .lock()
                            .unwrap()
                            .push(inner.ws.gate.try_lock().is_err());
                    }
                    u64::MAX
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap(),
    );
    opts.store_wrapper = Some(Arc::new(move |_| wrapped.clone()));
    let daemon = Daemon::start(opts).await.unwrap();
    let inner = &daemon.inner;
    daemon_ref.set(Arc::downgrade(inner)).unwrap();
    let id = WorkspaceId("ws_1111111111111111".into());
    inner
        .ws
        .store
        .create_workspace(WorkspaceRecord {
            workspace_id: id.clone(),
            name: "test".into(),
            settings: Default::default(),
            roots: vec![],
            created_ms: 1,
            updated_ms: 1,
        })
        .await
        .unwrap();
    let conn = Arc::new(Conn::with_limit(1, ClientRole::Dev, 1024));
    let create = || {
        crate::commands::run(
            inner,
            &conn,
            DaemonCommand::CreateRule {
                rule: RuleDraft {
                    scope: RuleScope::Workspace {
                        workspace_id: id.clone(),
                    },
                    tool_kind: ToolKind::Execute,
                    tool_name: None,
                    matcher: RuleMatcher::CommandPrefix {
                        argv: vec!["git".into()],
                    },
                    path_scope: None,
                    decision: RuleDecision::Deny,
                },
            },
        )
    };
    create().await.unwrap();
    assert_eq!(&*writes.lock().unwrap(), &[true]);
    {
        let edit = inner.ws.edit(inner).await.unwrap();
        let pending = create();
        tokio::pin!(pending);
        tokio::select! {
            biased;
            result = &mut pending => panic!("bypassed Edit: {result:?}"),
            result = edit.store().remove_workspace(&id) => { result.unwrap(); }
        }
        drop(edit);
        assert_eq!(pending.await.unwrap_err().0, ErrorCode::Invalid);
    }
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

#[tokio::test]
async fn root_write_rechecks_blocks_and_excludes_only_its_root() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let root = |n: u32| RootRecord {
        root_id: RootId(format!("rt_{n:016x}")),
        position: n,
        path: temp.path().join(n.to_string()),
        common_dir: temp.path().join(format!("{n}/.git")),
        trusted_sha256: None,
    };
    let ws = WorkspaceRecord {
        workspace_id: WorkspaceId("ws_1111111111111111".into()),
        name: "example".into(),
        settings: Default::default(),
        roots: vec![root(1), root(2)],
        created_ms: 1,
        updated_ms: 1,
    };
    let a = &ws.roots[0].root_id;
    let b = &ws.roots[1].root_id;
    let edit = inner.ws.edit(inner).await.unwrap();
    edit.store_then_post(
        edit.store().create_workspace(ws.clone()),
        ServerMessage::WorkspaceUpdated {
            workspace: discovery::workspace(&ws),
        },
    )
    .await
    .unwrap();
    drop(edit);
    let until = Instant::now() + COMMAND_DEADLINE;
    let first = RootWrite::acquire(inner, a, None, until).await.unwrap();
    let second = RootWrite::acquire(inner, b, None, until).await.unwrap();
    assert!(inner.ws.root_lock(a).try_lock().is_err());
    assert!(inner.ws.root_lock(b).try_lock().is_err());
    assert_eq!(
        command(
            inner,
            DaemonCommand::RemoveWorkspace {
                workspace_id: ws.workspace_id.clone()
            }
        )
        .await
        .unwrap_err()
        .0,
        ErrorCode::Busy
    );
    let owner = ProcessOwner::Git {
        root: Some(a.clone()),
        worktree: None,
        op: None,
        path: ws.roots[0].path.clone(),
    };
    let recorder = Recorder::new(inner, None);
    let id = recorder.intent(&owner).await.unwrap();
    let pending = inner.ws.store.processes().await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].owner, owner);
    assert!(pending[0].identity.is_none());
    let identity = atrium_host::supervise::ProcessIdentity {
        pid: 0,
        pgid: 0,
        start_time: 0,
        executable: temp.path().join("fake"),
    };
    recorder.confirm(id, &identity).await.unwrap();
    assert_eq!(
        inner.ws.store.processes().await.unwrap()[0].identity,
        Some(identity)
    );
    recorder.unverified(id, "unverified").await;
    assert!(inner.ws.store.processes().await.unwrap().is_empty());
    let blocks = inner.ws.store.blocks().await.unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(
        inner.hub().ws.blocks.get(&blocks[0].block_id),
        Some(&blocks[0])
    );
    // The lock was already held when the block landed. A git method's
    // very first process must now fail at intent, before exec.
    let ctx = atrium_git::GitCtx {
        owner: owner.clone(),
        deadline: until,
        cancel: Default::default(),
    };
    assert!(matches!(
        first.git().discover(&ctx, temp.path()).await,
        Err(atrium_git::GitError::Record(_))
    ));
    let read = recorder.intent(&owner).await.unwrap();
    recorder.clear(read).await; // abandoned before spawn
    assert!(inner.ws.store.processes().await.unwrap().is_empty());
    drop(first);
    assert!(matches!(
        RootWrite::acquire(inner, a, None, until).await,
        Err((ErrorCode::Blocked, _))
    ));
    drop(second);
    assert!(RootWrite::acquire(inner, b, None, until).await.is_ok());
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

#[test]
fn directory_swap_invalidates_a_probe() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap().join("root");
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    let checkout = config::Checkout::open(&dir).unwrap();
    checkout.verify().unwrap();
    std::fs::rename(&dir, temp.path().join("saved")).unwrap();
    std::fs::create_dir_all(dir.join(".git")).unwrap();
    assert_eq!(checkout.verify().unwrap_err().0, ErrorCode::Precondition);
}

#[tokio::test]
async fn expired_disk_work_is_never_started() {
    let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = called.clone();
    let result = disk(&CancelToken::default(), Instant::now(), move || {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    })
    .await;
    assert_eq!(result, Err(deadline()));
    assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
}

const WS: &str = "ws_1111111111111111";
const ROOT: &str = "rt_1111111111111111";

/// A command's deadline is one for all its waits: past it, none of them
/// starts, though Edit, the registration and the root are all taken.
#[tokio::test]
async fn an_expired_command_waits_for_nothing() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let (ws, root) = (WorkspaceId(WS.into()), RootId(ROOT.into()));
    let edit = inner.ws.edit(inner).await.unwrap();
    let registration = inner.ws.registration.lock().await;
    let root_lock = inner.ws.root_lock(&root).lock_owned().await;
    let now = Instant::now();
    assert_eq!(
        at_once(inner.ws.edit_until(inner, now)).await.err(),
        Some(deadline())
    );
    let current = at_once(config::current(inner, &ws, &root, now)).await;
    assert_eq!(current.err(), Some(deadline()));
    let paths = vec![temp.path().join("root").display().to_string()];
    let added = at_once(registration::add(inner, None, None, paths, now)).await;
    assert_eq!(added, Err(deadline()));
    let acquired = at_once(RootWrite::acquire(inner, &root, None, now)).await;
    assert_eq!(acquired.err(), Some(deadline()));
    let remove = DaemonCommand::RemoveWorkspace { workspace_id: ws };
    assert_eq!(at_once(dispatch(inner, remove, now)).await, Err(deadline()));
    drop((edit, registration, root_lock));
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

/// The wait for Edit comes after the one for the root, and is within the
/// same deadline: past it, the root is free for others.
#[tokio::test]
async fn a_root_is_let_go_at_the_deadline_while_edit_is_held() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let root = RootId(ROOT.into());
    let edit = inner.ws.edit(inner).await.unwrap();
    let until = Instant::now() + Duration::from_millis(50);
    // An Edit wait with a deadline of its own would end at 8 s.
    let acquired = timeout(
        COMMAND_DEADLINE / 2,
        RootWrite::acquire(inner, &root, None, until),
    );
    assert_eq!(acquired.await.unwrap().err(), Some(deadline()));
    assert!(inner.ws.root_lock(&root).try_lock().is_ok());
    drop(edit);
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

/// Each wait of a command ends when the daemon stops, with its answer. What
/// must still be stored goes on waiting.
#[tokio::test]
async fn a_stop_ends_every_wait_of_a_command() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let (free, busy) = (RootId(ROOT.into()), RootId("rt_2222222222222222".into()));
    let edit = inner.ws.edit(inner).await.unwrap();
    let registration = inner.ws.registration.lock().await;
    let root_lock = inner.ws.root_lock(&busy).lock_owned().await;
    let until = Instant::now() + 10 * COMMAND_DEADLINE;
    let path = temp.path().canonicalize().unwrap().join("root");
    std::fs::create_dir(&path).unwrap();
    let paths = vec![path.display().to_string()];
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let (looks, looking) = tokio::sync::oneshot::channel();
    let stop = inner.ws.stop_token();
    let recorder = Recorder::new(inner, None);
    let probe = ProcessOwner::Git {
        op: None,
        root: None,
        worktree: None,
        path: path.clone(),
    };
    // It is woken once: when it has looked at its path.
    let woken = Arc::new(Woken::default());
    let mut waits: Vec<std::pin::Pin<Box<dyn Future<Output = Failure> + '_>>> = vec![
        Box::pin(async { inner.ws.edit_until(inner, until).await.err().unwrap() }),
        Box::pin(async {
            let root = RootWrite::acquire(inner, &busy, None, until).await;
            root.err().unwrap()
        }),
        Box::pin(async {
            let root = RootWrite::acquire(inner, &free, None, until).await;
            root.err().unwrap()
        }),
        Box::pin(async {
            let refused = recorder.intent(&probe).await.unwrap_err();
            failure(ErrorCode::Busy, refused)
        }),
        Box::pin(async {
            let look = move || {
                looks.send(()).unwrap();
                Ok(wait.recv().is_ok())
            };
            disk(stop, until, look).await.unwrap_err()
        }),
        Box::pin(async {
            let added = registration::add(inner, None, None, paths, until).await;
            added.unwrap_err()
        }),
    ];
    let outcome = tokio::spawn({
        let inner = inner.clone();
        async move { inner.ws.edit(&inner).await.map(drop) }
    });
    // Each goes as far as its wait. The registration, which is the last, first
    // looks at its path, and the next step brings it to its lock.
    let waker = woken.clone().into();
    let mut step = |work: &mut std::pin::Pin<Box<dyn Future<Output = Failure> + '_>>| {
        let waits = work
            .as_mut()
            .poll(&mut std::task::Context::from_waker(&waker));
        assert!(waits.is_pending(), "it doesn't wait: {waits:?}");
    };
    waits.iter_mut().for_each(&mut step);
    let looked = timeout(COMMAND_DEADLINE, async {
        looking.await.unwrap();
        woken.0.notified().await;
    });
    looked.await.unwrap();
    step(waits.last_mut().unwrap());
    stop.cancel();
    for work in waits {
        let ended = timeout(COMMAND_DEADLINE, work).await;
        assert_eq!(ended.unwrap(), blocks::stopping());
    }
    assert!(!outcome.is_finished());
    drop(edit);
    outcome.await.unwrap().unwrap();
    drop((registration, root_lock, release));
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

/// S14: one deadline for the whole registration. Its last step doesn't get a
/// new one.
#[tokio::test]
async fn a_registrations_last_step_has_the_commands_deadline() {
    let name = "workspaces::tests::a_registrations_last_step_has_the_commands_deadline";
    if !isolated(name).await {
        return;
    }
    let bench = Bench::new("[checks]\nx = 'true'").await;
    let inner = bench.inner();
    let other = Path::new(&bench.main.path).with_file_name("other");
    std::fs::create_dir(&other).unwrap();
    git(&other, &["init", "-q", "-b", "dev"]).await;
    let paths = vec![other.display().to_string()];
    // The store's list of worktrees is read after the probe, under Edit.
    let held = bench.gates.before("worktrees");
    let until = Instant::now() + COMMAND_DEADLINE / 2;
    let adding = registration::add(inner, None, None, paths, until);
    let (added, ()) = tokio::join!(adding, held.reached());
    assert_eq!(added, Err(deadline()));
    assert!(until.elapsed() < COMMAND_DEADLINE / 2);
    drop(held);
    bench.gates.clear("worktrees");
    crate::checks::tests::stop(bench.daemon).await;
}

/// A disk that doesn't answer keeps neither the command, nor the daemon, nor
/// the process.
#[test]
fn a_stop_leaves_a_look_at_the_disk_that_hangs() {
    let (ended, end) = std::sync::mpsc::channel();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let answer = runtime.block_on(async move {
            let temp = tempfile::tempdir_in("/tmp").unwrap();
            let daemon = start(temp.path()).await;
            let (started, ready) = tokio::sync::oneshot::channel();
            let inner = daemon.inner.clone();
            let command = tokio::spawn(async move {
                let hangs = |inner: Arc<Inner>, until| async move {
                    let look = move || {
                        started.send(()).unwrap();
                        wait.recv().ok();
                        Ok(Value::Null)
                    };
                    disk(inner.ws.stop_token(), until, look).await
                };
                run_command(&inner, hangs).await
            });
            ready.await.unwrap();
            daemon.stop(true);
            daemon.stopped().await;
            command.await.unwrap()
        });
        // As at the end of `main`.
        drop(runtime);
        ended.send(answer).unwrap();
    });
    let answer = end.recv_timeout(4 * COMMAND_DEADLINE);
    let look_is_over = release.send(()).is_err();
    assert_eq!(answer.unwrap(), Err(blocks::stopping()));
    assert!(!look_is_over);
}

/// A repository whose disk hangs between two of the probe's processes keeps
/// nobody else from registering one. A process that still runs at the deadline
/// is waited for.
#[tokio::test]
async fn stalled_probe_releases_registration() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = daemon.inner.clone();
    for stopped in [false, true] {
        let until = match stopped {
            false => Instant::now() + Duration::from_millis(50),
            true => Instant::now() + 10 * COMMAND_DEADLINE,
        };
        let (recorded, process) = tokio::sync::oneshot::channel();
        let (end, ended) = tokio::sync::oneshot::channel::<()>();
        let (release, hang) = std::sync::mpsc::channel::<()>();
        let recorder = Recorder::new(&inner, None);
        let probing = tokio::spawn({
            let (inner, recorder) = (inner.clone(), recorder.clone());
            let path = temp.path().to_owned();
            async move {
                let _registration = inner.ws.registration.lock().await;
                let given = recorder.clone();
                let work = async move |_: Git| {
                    let owner = ProcessOwner::Git {
                        op: None,
                        root: None,
                        worktree: None,
                        path,
                    };
                    let id = recorder.intent(&owner).await.unwrap();
                    recorded.send(()).unwrap();
                    ended.await.unwrap();
                    recorder.clear(id).await;
                    // The disk, on the thread that polls git.
                    hang.recv().ok();
                    Ok(())
                };
                discovery::probe_with(&inner, given, Path::new("probe"), until, work).await
            }
        });
        process.await.unwrap();
        match stopped {
            false => tokio::time::sleep_until(until.into()).await,
            true => daemon.stop(true),
        }
        // Its process hasn't ended.
        let still = timeout(Duration::from_millis(50), inner.ws.registration.lock());
        assert!(still.await.is_err());
        end.send(()).unwrap();
        let free = timeout(COMMAND_DEADLINE, inner.ws.registration.lock());
        drop(free.await.expect("another one can be registered"));
        let late = if stopped {
            blocks::stopping()
        } else {
            deadline()
        };
        assert_eq!(probing.await.unwrap(), Err(late));
        assert!(inner.ws.store.processes().await.unwrap().is_empty());
        assert!(release.send(()).is_ok(), "the look still hangs");
    }
    drop(inner);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

/// A process refused because the daemon is stopping says so, even if there
/// is a safety block too.
#[tokio::test]
async fn a_probe_that_a_stop_refused_says_so() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let refused = || discovery::git_error(inner, GitError::Record("refused".into())).0;
    assert_eq!(refused(), ErrorCode::Internal);
    for n in 0..BLOCKS_STOP_ALL {
        inner.hub().ws.post(ServerMessage::BlockUpdated {
            block: Block {
                block_id: BlockId(format!("blk_{n:016x}")),
                resource: BlockedResource::Path { path: "/p".into() },
                kind: BlockKind::CleanupUnverified {
                    message: "unverified".into(),
                },
                since_ms: 1,
            },
        });
    }
    assert_eq!(refused(), ErrorCode::Blocked);
    let cancelled = GitError::Cancelled { cleaned: true };
    assert_eq!(discovery::git_error(inner, cancelled), blocks::stopping());
    daemon.stop(false);
    assert_ne!(inner.phase(), Phase::Running);
    assert_eq!(refused(), ErrorCode::Busy);
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

/// The time is up while an operation still cleans up: the stop ends, and no
/// process starts after it.
#[tokio::test]
async fn a_stop_is_bounded_and_closes_at_its_end() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let running = crate::git_ops::track(inner, "op_1111111111111111").unwrap();
    let work = stop_within(inner, Duration::from_millis(50));
    let cancelled = async {
        running.cancel.cancelled().await;
        assert!(!inner.ws.is_closed(), "its cleanup starts processes");
    };
    timeout(COMMAND_DEADLINE, async { tokio::join!(cancelled, work) })
        .await
        .unwrap();
    assert!(inner.ws.is_closed());
    drop(running);
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

/// S13: the time of the stop is over while a process is being recorded. The
/// record is refused and deleted, however late the store is with it.
#[tokio::test]
async fn closed_between_intent_and_spawn() {
    if !isolated("workspaces::tests::closed_between_intent_and_spawn").await {
        return;
    }
    let bench = Bench::new("[checks]\nx = 'true'").await;
    let inner = bench.inner();
    let root_id = &bench.main.root_id;
    let until = Instant::now() + 10 * COMMAND_DEADLINE;
    let guard = RootWrite::acquire(inner, root_id, None, until)
        .await
        .unwrap();
    // Nothing but the closing tells this one to stop.
    let never = CancelToken::default();
    let path = Path::new(&bench.main.path);
    let ctx = crate::git_ops::context(root_id, None, path, None, until, &never);
    let held = bench.gates.after("process_intent");
    // One process, so whether it was started is whether this works.
    let repo = atrium_git::Repo {
        main: path.into(),
        common_dir: path.join(".git"),
    };
    let cleanup = guard.git().resolve(&ctx, &repo, "dev");
    let closing = async {
        held.reached().await;
        inner.phase.send_replace(Phase::Stopping);
        let late = async {
            inner.ws.cleanup_token().cancelled().await;
            drop(held);
        };
        tokio::join!(stop_within(inner, Duration::ZERO), late);
    };
    let (ended, ()) = tokio::join!(cleanup, closing);
    assert!(matches!(ended, Err(GitError::Record(_))), "{ended:?}");
    assert!(inner.ws.store.processes().await.unwrap().is_empty());
    drop(guard);
    crate::checks::tests::stop(bench.daemon).await;
}

/// A cleanup that is overdue is told, and so is whoever waits to record a
/// process for one. What is being recorded has Edit, and is waited for.
#[tokio::test]
async fn a_stop_ends_overdue_cleanups_and_waits_for_edit() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let daemon = start(temp.path()).await;
    let inner = &daemon.inner;
    let running = crate::git_ops::track(inner, "op_1111111111111111").unwrap();
    let edit = inner.ws.edit(inner).await.unwrap();
    let cleanup = inner.ws.cleanup_token();
    let root = RootId(ROOT.into());
    let recorder = Recorder::new(inner, Some(WriteScope { root, tree: None }));
    let owner = ProcessOwner::Git {
        op: None,
        root: Some(RootId(ROOT.into())),
        worktree: None,
        path: temp.path().into(),
    };
    let mut record = recorder.intent(&owner);
    let (seen, mut closed) = tokio::sync::oneshot::channel();
    let overdue = async {
        running.cancel.cancelled().await;
        assert!(!cleanup.is_cancelled(), "it has its time");
        tokio::select! {
            biased;
            () = cleanup.cancelled() => {}
            ended = &mut record => panic!("it waits for Edit: {ended:?}"),
        }
        assert!(inner.ws.is_closed());
        assert_eq!(at_once(record).await, Err(blocks::stopping().1));
        assert!(closed.try_recv().is_err(), "Edit is held");
        drop(edit);
    };
    let work = async {
        stop_within(inner, Duration::from_millis(50)).await;
        seen.send(()).unwrap();
    };
    timeout(COMMAND_DEADLINE, async { tokio::join!(work, overdue) })
        .await
        .unwrap();
    assert!(closed.try_recv().is_ok());
    drop(running);
    daemon.stop(true);
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

/// S14: a read is ended by the stop, not by its own deadline.
#[tokio::test]
async fn a_stop_cancels_a_short_read() {
    let name = "workspaces::tests::a_stop_cancels_a_short_read";
    let Some(dir) = with_git(name).await else {
        return;
    };
    let daemon = start(&dir).await;
    let path = dir.join("main");
    let (_, worktree_id) = registered(&daemon.inner, &path).await;
    // A clean filter that says that it runs, and then waits for a pipe that
    // nobody writes.
    let (ready, pipe) = (dir.join("ready"), dir.join("pipe"));
    for pipe in [&ready, &pipe] {
        let made = std::process::Command::new("mkfifo").arg(pipe).status();
        assert!(made.unwrap().success());
    }
    let filter = format!("echo >'{}'; read x <'{}'", ready.display(), pipe.display());
    git(&path, &["config", "filter.slow.clean", &filter]).await;
    std::fs::write(path.join(".gitattributes"), "file filter=slow\n").unwrap();
    std::fs::write(path.join("file"), "two").unwrap();
    let inner = daemon.inner.clone();
    let diff = tokio::spawn(async move {
        let diff = DaemonCommand::GetDiff {
            worktree_id,
            scope: atrium_protocol::git::DiffScope::Uncommitted,
        };
        crate::worktrees::command(&inner, diff).await
    });
    let runs = tokio::net::unix::pipe::OpenOptions::new().open_receiver(&ready);
    let runs = runs.unwrap();
    timeout(COMMAND_DEADLINE, runs.readable())
        .await
        .unwrap()
        .unwrap();
    daemon.stop(true);
    assert_eq!(diff.await.unwrap(), Err(blocks::stopping()));
    timeout(COMMAND_DEADLINE, daemon.stopped()).await.unwrap();
}

/// A detached look continues to occupy its place until the OS thread exits.
/// Fill the process-wide budget in an isolated child.
#[tokio::test]
async fn stalled_reads_and_probes_share_a_bound() {
    use crate::checks::tests::{connect, receive, send, stop, until};
    use atrium_protocol::wire::{ClientMessage, CommandResult};
    if !isolated("workspaces::tests::stalled_reads_and_probes_share_a_bound").await {
        return;
    }
    let bench = Bench::new("[checks]\nx='true'").await;
    let inner = bench.inner();
    let mut client = connect(inner).await;
    let mut release = Vec::new();
    let limit = Instant::now() + 10 * COMMAND_DEADLINE;
    let first = Path::new(&bench.main.path);
    let mut requests = 0;
    for n in 0..MAX_LOOKS {
        let path = if n < PER_FOLDER {
            first.to_owned()
        } else {
            PathBuf::from(n.to_string())
        };
        let (started, ready) = tokio::sync::oneshot::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        release.push(go);
        let hang = move || {
            started.send(()).unwrap();
            wait.recv().ok();
        };
        let work = async {
            if n % 2 == 0 {
                disk_at(&path, inner.ws.stop_token(), limit, move || {
                    hang();
                    Ok(())
                })
                .await
            } else {
                discovery::probe_with(
                    inner,
                    Recorder::new(inner, None),
                    &path,
                    limit,
                    async move |_| {
                        hang();
                        Ok(())
                    },
                )
                .await
            }
        };
        tokio::select! {
            result = work => panic!("look {n}: {result:?}"),
            result = ready => result.unwrap(),
        }
        if n + 1 == PER_FOLDER || n + 1 == MAX_LOOKS {
            let other = Path::new("healthy");
            let saturated = n + 1 == MAX_LOOKS;
            let key = if saturated { other } else { first };
            let probe = discovery::probe_with(
                inner,
                Recorder::new(inner, None),
                key,
                limit,
                async move |_| Ok(()),
            );
            assert_eq!(at_once(probe).await.unwrap_err().0, ErrorCode::Busy);
            if !saturated {
                disk_at(other, inner.ws.stop_token(), limit, || Ok(()))
                    .await
                    .unwrap();
            }
            let command = DaemonCommand::GetConfig {
                workspace_id: bench.main.workspace_id.clone(),
                root_id: bench.main.root_id.clone(),
            };
            requests += 1;
            send(
                &mut client,
                json!(ClientMessage::Command {
                    request_id: requests,
                    command
                }),
            )
            .await;
            let reply = receive(&mut client).await;
            assert!(
                matches!(&reply,ServerMessage::Response{ result:CommandResult::Err{code:ErrorCode::Busy,message},..} if message.contains("filesystem")),
                "{reply:?}"
            );
        }
    }
    drop(release);
    until(async || LOOKS.lock().unwrap().is_empty()).await;
    disk_at(first, inner.ws.stop_token(), limit, || Ok(()))
        .await
        .unwrap();
    stop(bench.daemon).await;
}

#[tokio::test]
async fn a_probe_waits_for_the_intent_and_its_clear() {
    use crate::checks::tests::stop;
    if !isolated("workspaces::tests::a_probe_waits_for_the_intent_and_its_clear").await {
        return;
    }
    let bench = Bench::new("[checks]\nx='true'").await;
    let inner = bench.inner();
    let path = Path::new(&bench.main.path);
    let owner = ProcessOwner::Git {
        root: None,
        worktree: None,
        op: None,
        path: path.into(),
    };
    let recorder = Recorder::new(inner, None);
    let by = Instant::now() + 10 * COMMAND_DEADLINE;
    // An intent first polled after the probe returned cannot start.
    let ended = Recorder::new(inner, None);
    discovery::probe_with(inner, ended.clone(), path, by, async move |_| Ok(()))
        .await
        .unwrap();
    assert!(ended.intent(&owner).await.is_err());
    let held = bench.gates.after("process_intent");
    let clearing = bench.gates.before("process_clear");
    let given = recorder.clone();
    let work = async move |_: Git| {
        let id = recorder.intent(&owner).await.unwrap();
        recorder.clear(id).await;
        Ok(())
    };
    {
        let probe = discovery::probe_with(inner, given, path, by, work);
        tokio::pin!(probe);
        tokio::select! {
            result = &mut probe => panic!("early: {result:?}"),
            () = held.reached() => {}
        }
        inner.ws.stop_token().cancel();
        assert_eq!(inner.ws.store.processes().await.unwrap().len(), 1);
        tokio::select! {
            biased;
            result = &mut probe => panic!("still recording: {result:?}"),
            () = std::future::ready(()) => {}
        }
        drop(held);
        clearing.reached().await;
        tokio::select! {
            biased;
            result = &mut probe => panic!("still clearing: {result:?}"),
            () = std::future::ready(()) => {}
        }
        drop(clearing);
        assert_eq!(probe.await, Err(blocks::stopping()));
    }
    assert!(inner.ws.store.processes().await.unwrap().is_empty());
    stop(bench.daemon).await;
}

#[tokio::test]
async fn a_stuck_clear_ends_the_daemon() {
    use crate::checks::tests::stop;
    if !isolated("workspaces::tests::a_stuck_clear_ends_the_daemon").await {
        return;
    }
    let bench = Bench::new("[checks]\nx='true'").await;
    let inner = bench.inner();
    let recorder = Recorder::new(inner, None);
    let owner = ProcessOwner::Git {
        root: None,
        worktree: None,
        op: None,
        path: PathBuf::from(&bench.main.path),
    };
    let id = recorder.intent(&owner).await.unwrap();
    let held = bench.gates.before("process_clear");
    let clear = timeout(2 * COMMAND_DEADLINE, recorder.clear(id));
    tokio::join!(held.reached(), clear)
        .1
        .expect("bounded clear");
    assert_eq!(inner.phase(), Phase::Stopping);
    at_once(recorder.idle()).await;
    drop(held);
    stop(bench.daemon).await;
}
