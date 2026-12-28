//! What can come between a run and its next process: a newer run, a pause of
//! the runner, a drain, a stop, and the folders on the way.
use super::*;

const AFTER_TURN: &str = "[checks]\nran = 'echo >> @/ran'\n[checks.policy]\nrun_after = \"turn\"";

/// From here on a fingerprint of the main checkout leaves a line in `@/taken`
/// and lasts until `@/filter` is there: git gives a changed file to a filter
/// before it hashes it.
fn hold_fingerprints(bench: &Bench) {
    let root = Path::new(&bench.main.path);
    fs::write(root.join("held"), "one\n").unwrap();
    git(root, &["add", "held"]);
    git(root, &["commit", "-m", "held"]);
    let filter = format!(
        "echo \"$GIT_INDEX_FILE\" >> @/taken; {}; cat",
        waits("filter")
    );
    let filter = filter.replace('@', bench.temp.path().to_str().unwrap());
    git(root, &["config", "filter.hold.clean", &filter]);
    fs::create_dir_all(root.join(".git/info")).unwrap();
    fs::write(root.join(".git/info/attributes"), "held filter=hold\n").unwrap();
    fs::write(root.join("held"), "two, and longer\n").unwrap();
}

/// How many there were: each has an index of its own.
fn fingerprints(bench: &Bench) -> usize {
    let taken = fs::read_to_string(bench.file("taken")).unwrap_or_default();
    taken.lines().collect::<HashSet<_>>().len()
}

/// Queues the automatic run of a turn in the main checkout.
fn after_turn(bench: &Bench, turn: u32) -> tokio::task::JoinHandle<CheckRunSummary> {
    let inner = bench.inner().clone();
    let tree = bench.main.worktree_id.clone();
    let thread_id = inner.hub().members(&tree).remove(0);
    let trigger = CheckTrigger::AfterTurn {
        thread_id: thread_id.clone(),
        incarnation: 1,
        turn,
    };
    tokio::spawn(async move {
        let soon = by(Instant::now() + SOON);
        let run = enqueue(&inner, &tree, None, Some(thread_id), trigger, &soon);
        run.await.unwrap()
    })
}

/// A bench with automatic checks, and an agent in its main checkout.
async fn automatic() -> (Bench, Started) {
    let mut bench = Bench::new(AFTER_TURN).await;
    bench.settings(|s| s.auto_checks = true).await;
    let main = bench.main.clone();
    bench.start(&main).await.unwrap().unwrap();
    let agent = bench.agent().await;
    hold_fingerprints(&bench);
    (bench, agent)
}

/// The older run gave way before it ever ran.
async fn replaced(bench: &Bench, old: &CheckRunSummary, new: &CheckRunSummary) {
    let (outcome, old) = bench.ended(&old.run_id).await;
    let by = new.run_id.clone();
    assert_eq!(outcome, RunOutcome::Superseded { by });
    assert_eq!(old.results[0].status, CheckStatus::Skipped);
    assert_eq!((old.slot, old.started_at_ms), (None, None));
}

/// S2: a newer turn's run replaces one that takes its first fingerprint. That
/// one ends at once, and git doesn't read the tree a second time for it.
#[tokio::test]
async fn a_run_replaced_during_its_first_fingerprint_takes_no_other() {
    let name = "checks::tests::starts::a_run_replaced_during_its_first_fingerprint_takes_no_other";
    if !isolated(name).await {
        return;
    }
    let (bench, agent) = automatic().await;
    let old = after_turn(&bench, 1).await.unwrap();
    until(async || fingerprints(&bench) == 1).await;
    let new = after_turn(&bench, 2).await.unwrap();
    // While git is still held.
    replaced(&bench, &old, &new).await;
    bench.open("filter");
    assert_eq!(bench.ended(&new.run_id).await.0, RunOutcome::Passed);
    assert_eq!((fingerprints(&bench), bench.lines("ran")), (3, 1));
    drop(agent);
    stop(bench.daemon).await;
}

/// The same a moment later: the runner has the fingerprint and reports the
/// start, which waits for the `Edit` that the newer run holds. The runner
/// doesn't replace that one any more, and it hasn't started either.
#[tokio::test]
async fn a_run_replaced_before_its_start_is_stored_never_starts() {
    let name = "checks::tests::starts::a_run_replaced_before_its_start_is_stored_never_starts";
    if !isolated(name).await {
        return;
    }
    let (bench, agent) = automatic().await;
    let old = after_turn(&bench, 1).await.unwrap();
    until(async || fingerprints(&bench) == 1).await;
    let held = bench.gates.before("insert_run");
    let new = after_turn(&bench, 2);
    held.reached().await;
    bench.open("filter");
    let state = &bench.inner().ws.checks;
    until(async || *state.reading.borrow() == 0).await;
    // Nothing shows that the report waits. Without this much time for it, the
    // runner would replace the run itself, and this would prove less.
    tokio::time::sleep(Duration::from_millis(500)).await;
    bench.gates.clear("insert_run");
    drop(held);
    let new = new.await.unwrap();
    replaced(&bench, &old, &new).await;
    assert_eq!(bench.ended(&new.run_id).await.0, RunOutcome::Passed);
    assert_eq!((fingerprints(&bench), bench.lines("ran")), (3, 1));
    drop(agent);
    stop(bench.daemon).await;
}

/// The runner lets go of a fingerprint at once when the daemon stops. Its git
/// has to be accounted for before the daemon goes, or its row stays.
#[tokio::test]
async fn a_stop_waits_for_the_git_of_a_dropped_fingerprint() {
    let name = "checks::tests::starts::a_stop_waits_for_the_git_of_a_dropped_fingerprint";
    if !isolated(name).await {
        return;
    }
    let bench = Bench::new("[checks]\nran = 'echo >> @/ran'").await;
    hold_fingerprints(&bench);
    bench.run().await;
    until(async || fingerprints(&bench) == 1).await;
    let inner = bench.inner().clone();
    let held = bench.gates.before("process_clear");
    let mut daemon = bench.daemon;
    daemon.stop(true);
    held.reached().await;
    // Not `stopped`: that waits for `inner` too, which this test holds.
    let early = tokio::time::timeout(Duration::from_secs(2), daemon.served()).await;
    assert!(early.is_err(), "git still has its row");
    drop(held);
    tokio::time::timeout(STOPS, daemon.served()).await.unwrap();
    assert!(inner.ws.store.processes().await.unwrap().is_empty());
    drop(inner);
    stop(daemon).await;
}

/// Pauses the runner: a run in the linked worktree can't store its start.
async fn pause(bench: &Bench) {
    bench.gates.fail("update_run");
    let tree = &bench.linked.worktree_id;
    let soon = by(Instant::now() + SOON);
    let run = enqueue(bench.inner(), tree, None, None, CheckTrigger::Manual, &soon);
    let run = run.await.unwrap();
    // Its end is stored later, which also ends the pause.
    until(async || {
        let runs = bench.inner().ws.store.runs(tree).await.unwrap();
        let found = runs.iter().find(|found| found.run_id == run.run_id);
        let outcome = RunOutcome::Interrupted;
        found.unwrap().state == CheckRunState::Finished { outcome }
    })
    .await;
    bench.gates.clear("update_run");
}

/// §3.5: a pause during the first fingerprint sends the run back to the queue.
/// It starts over in another task, which is the one that may read the tree.
#[tokio::test]
async fn a_run_paused_during_its_first_fingerprint_starts_over() {
    let name = "checks::tests::starts::a_run_paused_during_its_first_fingerprint_starts_over";
    if !isolated(name).await {
        return;
    }
    let bench = Bench::new("[checks]\nran = 'echo $ATRIUM_WORKTREE >> @/ran'").await;
    bench.settings(|s| s.runner_slots = 2).await;
    hold_fingerprints(&bench);
    let run = bench.run().await.run_id;
    until(async || fingerprints(&bench) == 1).await;
    pause(&bench).await;
    let waiting = bench.when(&run, |_| true).await;
    assert_eq!(waiting.state, CheckRunState::Queued);
    bench.open("filter");
    let (outcome, run) = bench.ended(&run).await;
    assert_eq!(outcome, RunOutcome::Passed);
    // The one before it was read again, and the one after it.
    assert_eq!(fingerprints(&bench), 3);
    assert_eq!(run.changed_during_run, Some(false));
    assert_eq!(bench.lines("ran"), 1);
    stop(bench.daemon).await;
}

/// S2: after a pause the runner asks again before the next check of a run that
/// has started. That the daemon drains is no reason to hold that one.
#[tokio::test]
async fn a_started_run_goes_on_after_a_pause_while_the_daemon_drains() {
    let name = "checks::tests::starts::a_started_run_goes_on_after_a_pause_while_the_daemon_drains";
    if !isolated(name).await {
        return;
    }
    let toml = format!(
        "[checks]\none = 'touch @/one; {}'\ntwo = 'echo >> @/two'",
        waits("go")
    );
    let mut bench = Bench::new(&toml).await;
    bench.settings(|s| s.runner_slots = 2).await;
    let main = bench.main.clone();
    let thread = bench.start(&main).await.unwrap().unwrap().thread_id;
    let mut agent = bench.agent().await;
    agent.busy(1).await;
    let inner = bench.inner().clone();
    until(async || inner.sessions()[&thread].turn_running()).await;
    let run = bench.run().await.run_id;
    until(async || bench.file("one").exists()).await;
    pause(&bench).await;
    bench.daemon.stop(false);
    until(async || inner.phase() == Phase::Draining).await;
    bench.open("go");
    assert_eq!(bench.ended(&run).await.0, RunOutcome::Passed);
    assert_eq!(inner.phase(), Phase::Draining);
    assert_eq!(bench.lines("two"), 1);
    drop(agent);
    stop(bench.daemon).await;
}

/// S8: a folder on the way to a checkout or to a build slot is only entered. A
/// home or a cache that can't be listed (`0711`, `0311`) is no obstacle.
#[tokio::test]
async fn a_folder_on_the_way_needs_only_to_be_entered() {
    let name = "checks::tests::starts::a_folder_on_the_way_needs_only_to_be_entered";
    if !isolated(name).await {
        return;
    }
    struct Mode(PathBuf);
    impl Mode {
        fn set(&self, mode: u32) {
            fs::set_permissions(&self.0, fs::Permissions::from_mode(mode)).unwrap();
        }
    }
    impl Drop for Mode {
        fn drop(&mut self) {
            // Or it can't be removed.
            self.set(0o700);
        }
    }
    let bench = Bench::new("[checks]\nran = 'echo >> @/ran'").await;
    // The checkout and the cache are both below it.
    let home = Mode(bench.file("home"));
    home.set(0o311);
    // Root lists it anyway, and then this proves nothing.
    let root = rustix::process::geteuid().is_root();
    assert_eq!(fs::read_dir(&home.0).is_ok(), root);
    let run = bench.run().await.run_id;
    let (outcome, run) = bench.ended(&run).await;
    assert_eq!(outcome, RunOutcome::Passed, "{run:?}");
    assert_eq!(bench.lines("ran"), 1);
    drop(home);
    stop(bench.daemon).await;
}

#[test]
fn a_walk_from_the_root_follows_no_link() {
    use super::super::files::{folder_at, names};
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let above = temp.path().canonicalize().unwrap().join("above");
    let inside = above.join("inside");
    fs::create_dir_all(&inside).unwrap();
    fs::write(inside.join("file"), "text").unwrap();
    symlink(&above, temp.path().join("way")).unwrap();
    symlink(&inside, above.join("last")).unwrap();
    assert_eq!(names(&folder_at(&inside).unwrap()).unwrap(), ["file"]);
    folder_at(Path::new("/")).unwrap();
    let way = above.with_file_name("way").join("inside");
    for path in [&way, &above.join("last"), &inside.join("file")] {
        assert!(folder_at(path).is_err(), "{path:?}");
    }
    assert!(folder_at(&inside.join("..")).is_err());
    assert!(folder_at(Path::new("tmp")).is_err());
}
