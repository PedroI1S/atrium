use super::*;
use atrium_host::supervise::{self, CancelToken, ProcessOwner};
use atrium_protocol::checks::*;
use atrium_protocol::limits::*;
use atrium_protocol::thread::Cleanup;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::process::Stdio;
use std::sync::Mutex;
use tokio::io::AsyncReadExt;

pub(crate) struct Inner {
    config: RunnerConfig,
    sink: Arc<dyn RunSink>,
    recorder: Arc<dyn ProcessRecorder>,
    state: Mutex<State>,
    notify: tokio::sync::Notify,
    #[cfg(test)]
    spawn_failure: Mutex<Option<supervise::SpawnFailure>>,
    #[cfg(test)]
    hold_before_lock: Mutex<Option<std::sync::mpsc::Sender<()>>>,
    #[cfg(test)]
    before_spawn: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
#[derive(Default)]
struct State {
    queue: VecDeque<(RunRequest, CheckRunSummary, CancelToken)>,
    active: HashMap<CheckRunId, (WorkspaceId, u32, CancelToken)>,
    slots: HashMap<WorkspaceId, u32>,
    paused: bool,
    /// How often the runner was paused. A `may_start` answer from before the
    /// last pause no longer counts (`Permit`).
    pauses: u64,
    closed: bool,
    generation: u64,
    shutdown_deadline: Option<tokio::time::Instant>,
    closing: usize,
    held: HashSet<(CheckRunId, u32)>,
    starting: HashMap<CheckRunId, RunRequest>,
    superseded: HashMap<CheckRunId, CheckRunId>,
}
/// What the last `may_start` of a run allowed, kept for all its checks.
struct Permit {
    slot: u32,
    /// `State::pauses` when it was asked: a pause after that takes the `Start`
    /// back. `None` after a `Hold`.
    pauses: Option<u64>,
}
// A future can be dropped while waiting on the recorder or the pipe. Keep
// the unreaped leader pinned until the group has gone, even on that path.
struct ChildGuard(supervise::SupervisedChild);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.0.child.id().is_some() {
            let _ = supervise::request_stop(&self.0);
            let _ = supervise::terminate_blocking(&mut self.0, Duration::ZERO);
        }
        // A dropped task leaves its durable row for recovery. It must not
        // claim clear without completing the recorder callback.
    }
}
fn expand(value: &str, vars: &[(&str, OsString)]) -> OsString {
    let mut remaining = value;
    let mut out = OsString::new();
    while let Some(start) = remaining.find("${") {
        out.push(&remaining[..start]);
        let reference = &remaining[start + 2..];
        let Some(end) = reference.find('}') else {
            out.push(&remaining[start..]);
            return out;
        };
        if let Some((_, value)) = vars.iter().find(|(name, _)| *name == &reference[..end]) {
            out.push(value);
        } else {
            out.push(&remaining[start..start + end + 3]);
        }
        remaining = &reference[end + 1..];
    }
    out.push(remaining);
    out
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn bounded(message: impl ToString) -> String {
    let mut s = message.to_string();
    if s.len() > MAX_CHECK_ERROR_BYTES {
        let mut n = MAX_CHECK_ERROR_BYTES - '…'.len_utf8();
        while !s.is_char_boundary(n) {
            n -= 1;
        }
        s.truncate(n);
        s.push('…');
    }
    s
}
fn finish(row: &mut CheckRunSummary, outcome: RunOutcome) {
    row.state = CheckRunState::Finished { outcome };
    row.finished_at_ms = Some(now());
    for r in &mut row.results {
        if r.status == CheckStatus::Pending {
            r.status = CheckStatus::Skipped;
        }
    }
}
fn definitions(req: &RunRequest) -> Vec<CheckDef> {
    req.config
        .prepare
        .iter()
        .chain(
            req.config
                .checks
                .iter()
                .filter(|c| req.selected.is_empty() || req.selected.contains(&c.name)),
        )
        .cloned()
        .collect()
}
impl Inner {
    pub(crate) fn new(
        config: RunnerConfig,
        sink: Arc<dyn RunSink>,
        recorder: Arc<dyn ProcessRecorder>,
    ) -> Arc<Self> {
        Arc::new(Self {
            config,
            sink,
            recorder,
            state: Mutex::new(State::default()),
            notify: tokio::sync::Notify::new(),
            #[cfg(test)]
            spawn_failure: Mutex::new(None),
            #[cfg(test)]
            hold_before_lock: Mutex::new(None),
            #[cfg(test)]
            before_spawn: Mutex::new(None),
        })
    }
    pub(crate) fn set_slots(self: &Arc<Self>, workspace: &WorkspaceId, slots: u32) {
        self.state
            .lock()
            .unwrap()
            .slots
            .insert(workspace.clone(), slots.clamp(1, MAX_RUNNER_SLOTS));
        self.wake();
    }
    pub(crate) fn wake(self: &Arc<Self>) {
        {
            let mut s = self.state.lock().unwrap();
            s.paused = false;
            s.generation += 1;
            s.held.clear();
        }
        self.notify.notify_waiters();
        self.schedule();
    }
    pub(crate) fn enqueue(self: &Arc<Self>, req: RunRequest) -> Result<CheckRunSummary, RunError> {
        let row = CheckRunSummary {
            run_id: req.run_id.clone(),
            seq: req.seq,
            workspace_id: req.workspace_id.clone(),
            worktree_id: req.worktree_id.clone(),
            thread_id: req.thread_id.clone(),
            trigger: req.trigger.clone(),
            state: CheckRunState::Queued,
            results: definitions(&req)
                .iter()
                .map(|c| CheckResult {
                    name: c.name.clone(),
                    status: CheckStatus::Pending,
                    duration_ms: None,
                    output_bytes: 0,
                    dropped_bytes: 0,
                    log_error: false,
                })
                .collect(),
            complete: req.complete,
            config_sha256: req.config.sha256.clone(),
            slot: None,
            changed_during_run: None,
            cleanup: None,
            queued_at_ms: now(),
            started_at_ms: None,
            finished_at_ms: None,
        };
        let mut superseded = Vec::new();
        {
            let mut s = self.state.lock().unwrap();
            if s.closed {
                return Err(RunError::QueueFull);
            }
            // Decide the capacity before touching anything: a refused run
            // must not supersede (or cancel) the run it would have replaced.
            let after_turn = matches!(req.trigger, CheckTrigger::AfterTurn { .. });
            let replaces = |old: &RunRequest| {
                after_turn
                    && old.worktree_id == req.worktree_id
                    && matches!(old.trigger, CheckTrigger::AfterTurn { .. })
            };
            let counted = s
                .queue
                .iter()
                .filter(|(r, _, _)| r.workspace_id == req.workspace_id && !replaces(r))
                .count()
                + s.starting
                    .values()
                    .filter(|r| {
                        r.workspace_id == req.workspace_id
                            && !replaces(r)
                            && !s.superseded.contains_key(&r.run_id)
                    })
                    .count();
            if counted >= MAX_QUEUED_RUNS_PER_WORKSPACE {
                return Err(RunError::QueueFull);
            }
            if after_turn {
                let replaced: Vec<_> = s
                    .starting
                    .values()
                    .filter(|old| replaces(old))
                    .map(|r| r.run_id.clone())
                    .collect();
                for id in replaced {
                    s.superseded.insert(id.clone(), req.run_id.clone());
                    if let Some((_, _, token)) = s.active.get(&id) {
                        token.cancel();
                    }
                }
                s.queue.retain(|(old, row, _)| {
                    if old.worktree_id == req.worktree_id
                        && matches!(old.trigger, CheckTrigger::AfterTurn { .. })
                    {
                        let mut row = row.clone();
                        finish(
                            &mut row,
                            RunOutcome::Superseded {
                                by: req.run_id.clone(),
                            },
                        );
                        superseded.push(row);
                        false
                    } else {
                        true
                    }
                });
            }
            s.queue
                .push_back((req, row.clone(), CancelToken::default()));
            s.closing += superseded.len();
            for row in &superseded {
                s.held.retain(|(id, _)| id != &row.run_id);
            }
        }
        for row in superseded {
            self.close_queued(row);
        }
        self.schedule();
        Ok(row)
    }
    pub(crate) fn cancel(self: &Arc<Self>, id: &CheckRunId) -> bool {
        let mut s = self.state.lock().unwrap();
        if let Some((_, _, t)) = s.active.get(id) {
            t.cancel();
            return true;
        }
        if let Some(index) = s.queue.iter().position(|(r, _, _)| &r.run_id == id) {
            let (_, mut row, _) = s.queue.remove(index).unwrap();
            s.held.retain(|(run, _)| run != id);
            finish(&mut row, RunOutcome::Cancelled);
            s.closing += 1;
            drop(s);
            self.close_queued(row);
            return true;
        }
        false
    }
    fn close_queued(self: &Arc<Self>, row: CheckRunSummary) {
        // The caller reserves this completion under the queue's state lock.
        let this = self.clone();
        tokio::spawn(async move {
            this.persist(&row).await;
            this.state.lock().unwrap().closing -= 1;
            this.notify.notify_waiters();
        });
    }
    pub(crate) async fn shutdown(self: &Arc<Self>, grace: Duration) {
        {
            let mut s = self.state.lock().unwrap();
            s.closed = true;
            s.paused = false;
            let deadline = tokio::time::Instant::now() + grace;
            s.shutdown_deadline = Some(
                s.shutdown_deadline
                    .map_or(deadline, |old| old.min(deadline)),
            );
            s.generation += 1;
            s.held.clear();
            for (_, _, t) in &s.queue {
                t.cancel();
            }
            for (_, _, t) in s.active.values() {
                t.cancel();
            }
        }
        self.notify.notify_waiters();
        self.schedule();
        loop {
            let notified = self.notify.notified();
            {
                let s = self.state.lock().unwrap();
                if s.queue.is_empty() && s.active.is_empty() && s.closing == 0 {
                    break;
                }
            }
            notified.await;
        }
    }
    fn schedule(self: &Arc<Self>) {
        let mut s = self.state.lock().unwrap();
        if s.paused && !s.closed {
            return;
        }
        let mut i = 0;
        while i < s.queue.len() {
            let workspace = s.queue[i].0.workspace_id.clone();
            let slots = *s.slots.get(&workspace).unwrap_or(&1);
            let free = (0..slots).find(|n| {
                !s.active
                    .values()
                    .any(|(w, slot, _)| w == &workspace && slot == n)
                    && !s.held.contains(&(s.queue[i].0.run_id.clone(), *n))
            });
            if let Some(slot) = free {
                let (req, row, token) = s.queue.remove(i).unwrap();
                s.starting.insert(req.run_id.clone(), req.clone());
                s.active
                    .insert(req.run_id.clone(), (workspace, slot, token.clone()));
                let this = self.clone();
                let generation = s.generation;
                tokio::spawn(async move {
                    this.execute(req, row, token, slot, generation).await;
                });
            } else {
                i += 1;
            }
        }
    }
    async fn persist(&self, row: &CheckRunSummary) -> bool {
        if self.sink.updated(row).await.is_err() {
            let mut s = self.state.lock().unwrap();
            // A failed write must not re-pause shutdown's cancelled queue.
            s.paused = !s.closed;
            s.pauses += 1;
            false
        } else {
            true
        }
    }
    async fn wait_unpaused(&self, token: &CancelToken) {
        loop {
            let changed = self.notify.notified();
            if !self.state.lock().unwrap().paused || token.is_cancelled() {
                return;
            }
            tokio::select! {
                _ = changed => {},
                _ = token.cancelled() => return,
            }
        }
    }
    /// After a `Hold` at `generation`: until the next `wake`.
    async fn wait_woken(&self, generation: u64, token: &CancelToken) {
        loop {
            let changed = self.notify.notified();
            if self.state.lock().unwrap().generation != generation || token.is_cancelled() {
                return;
            }
            tokio::select! {
                _ = changed => {},
                _ = token.cancelled() => return,
            }
        }
    }
    /// Gives the slot of a run that isn't `Running` yet back, and the run its
    /// place in the queue.
    fn requeue(
        self: &Arc<Self>,
        mut s: std::sync::MutexGuard<'_, State>,
        req: RunRequest,
        row: CheckRunSummary,
        token: CancelToken,
    ) {
        s.active.remove(&req.run_id);
        s.starting.remove(&req.run_id);
        let index = s
            .queue
            .iter()
            .position(|(r, _, _)| r.seq > req.seq)
            .unwrap_or(s.queue.len());
        s.queue.insert(index, (req, row, token));
        drop(s);
        self.notify.notify_waiters();
        self.schedule();
    }
    /// `None` if it failed, or if a cancel or a stop came first. Dropping the
    /// call then ends its git (§3.5). The caller's own task polls it: the
    /// daemon knows the run by that.
    async fn fingerprint(&self, req: &RunRequest, token: &CancelToken) -> Option<String> {
        tokio::select! {
            // Once cancelled, no git is even started.
            biased;
            _ = token.cancelled() => None,
            seen = self.sink.fingerprint(&req.worktree_id, &req.worktree_path) => seen.ok(),
        }
    }
    async fn execute(
        self: Arc<Self>,
        req: RunRequest,
        mut row: CheckRunSummary,
        token: CancelToken,
        slot: u32,
        generation: u64,
    ) {
        let mut permit = {
            let s = self.state.lock().unwrap();
            if s.paused && !s.closed && !token.is_cancelled() {
                self.requeue(s, req, row, token);
                return;
            }
            // Read before `may_start` is asked: a pause during the call is
            // later than what it looked at.
            Permit {
                slot,
                pauses: Some(s.pauses),
            }
        };
        let decision = if token.is_cancelled() {
            StartDecision::Start
        } else {
            tokio::select! {
                _ = token.cancelled() => StartDecision::Start,
                decision = self.sink.may_start(&req.run_id, &req.worktree_id, slot, &req.config.sha256) => decision,
            }
        };
        if decision == StartDecision::Hold {
            // Keep this after any pre-lock token check: the regression test
            // must cancel only once execution has passed that old race point.
            #[cfg(test)]
            if let Some(signal) = self.hold_before_lock.lock().unwrap().take() {
                let _ = signal.send(());
            }
            {
                let mut s = self.state.lock().unwrap();
                if !token.is_cancelled() && !s.closed {
                    if generation == s.generation {
                        s.held.insert((req.run_id.clone(), slot));
                    }
                    self.requeue(s, req, row, token);
                    return;
                }
            }
        }
        let outcome = if token.is_cancelled() {
            RunOutcome::Cancelled
        } else if let StartDecision::Reject { message } = decision {
            RunOutcome::Error {
                message: bounded(message),
            }
        } else {
            match self.slot(&req.workspace_id, slot) {
                Err(e) => RunOutcome::Error {
                    message: bounded(e),
                },
                Ok(shared) => 'run: {
                    let before = self.fingerprint(&req, &token).await;
                    {
                        let mut s = self.state.lock().unwrap();
                        s.starting.remove(&req.run_id);
                        if token.is_cancelled() {
                            // As for any run cancelled before it was `Running`.
                            break 'run RunOutcome::Cancelled;
                        }
                        // Paused now or since `may_start`: the run is still a
                        // queued one, so it starts over. `may_start` is asked
                        // again, and the tree is read as it is by then.
                        if permit.pauses != Some(s.pauses) {
                            self.requeue(s, req, row, token);
                            return;
                        }
                    }
                    row.slot = Some(slot);
                    row.started_at_ms = Some(now());
                    row.state = CheckRunState::Running { position: 0 };
                    if !self.persist(&row).await {
                        self.release(&req.run_id);
                        return;
                    }
                    let mut outcome = RunOutcome::Passed;
                    let mut started = false;
                    for (position, def) in definitions(&req).iter().enumerate() {
                        self.wait_unpaused(&token).await;
                        if token.is_cancelled() {
                            outcome = RunOutcome::Cancelled;
                            break;
                        }
                        row.state = CheckRunState::Running {
                            position: position as u32,
                        };
                        row.results[position].status = CheckStatus::Running;
                        if !self.persist(&row).await {
                            self.release(&req.run_id);
                            return;
                        }
                        let (result, cleanup, ran) = self
                            .check(&req, def, &mut permit, position as u32, &shared, &token)
                            .await;
                        started |= ran;
                        let unverified = cleanup == Cleanup::Unverified;
                        row.cleanup = Some(cleanup);
                        let failed = result.status != CheckStatus::Passed;
                        let cancelled = result.status == CheckStatus::Cancelled;
                        let error = match &result.status {
                            CheckStatus::Error { message } => Some(message.clone()),
                            _ => None,
                        };
                        row.results[position] = result;
                        if !self.persist(&row).await {
                            self.release(&req.run_id);
                            return;
                        }
                        if cancelled {
                            outcome = RunOutcome::Cancelled;
                            break;
                        }
                        if let Some(message) = error {
                            outcome = RunOutcome::Error { message };
                            break;
                        }
                        if unverified {
                            outcome = RunOutcome::Error {
                                message: "process cleanup could not be verified".into(),
                            };
                            break;
                        }
                        if failed {
                            outcome = RunOutcome::Failed;
                            if req.config.fail_fast || position == 0 && req.config.prepare.is_some()
                            {
                                break;
                            }
                        }
                    }
                    // A run that started no check changed nothing: it ends at
                    // once, without git reading the whole tree again.
                    if started {
                        let after = self.fingerprint(&req, &token).await;
                        row.changed_during_run = before.zip(after).map(|(a, b)| a != b);
                    }
                    outcome
                }
            }
        };
        let outcome = self
            .state
            .lock()
            .unwrap()
            .superseded
            .remove(&req.run_id)
            .map(|by| RunOutcome::Superseded { by })
            .unwrap_or(outcome);
        finish(&mut row, outcome);
        self.persist(&row).await;
        self.release(&req.run_id);
    }
    fn release(self: &Arc<Self>, id: &CheckRunId) {
        {
            let mut s = self.state.lock().unwrap();
            s.active.remove(id);
            s.starting.remove(id);
            s.superseded.remove(id);
            s.held.retain(|(run, _)| run != id);
        }
        self.notify.notify_waiters();
        self.schedule();
    }
    fn slot(&self, workspace: &WorkspaceId, n: u32) -> io::Result<PathBuf> {
        let data = fs::canonicalize(&self.config.data_dir)?;
        let hash =
            sha256_hex(&[data.as_os_str().as_encoded_bytes(), workspace.0.as_bytes()].concat());
        let root = secure_parents(&self.config.slots_root)?;
        let base = root.join(&hash[..12]);
        secure_dir(&base)?;
        let path = base.join(n.to_string());
        secure_dir(&path)?;
        if fs::symlink_metadata(&path)?.uid() != fs::metadata(&data)?.uid() {
            return Err(io::Error::other("foreign slot owner"));
        }
        let marker = path.join(".atrium-slot");
        let expected = format!("{}\n{}\n", data.display(), workspace.0);
        ensure_marker(
            &marker,
            &expected,
            fs::metadata(&data)?.uid(),
            publish_marker,
        )?;
        Ok(path)
    }
    /// The `bool` says whether a process was started, or may have been.
    async fn check(
        &self,
        req: &RunRequest,
        def: &CheckDef,
        permit: &mut Permit,
        position: u32,
        shared: &Path,
        token: &CancelToken,
    ) -> (CheckResult, Cleanup, bool) {
        let start = std::time::Instant::now();
        let mut result = CheckResult {
            name: def.name.clone(),
            status: CheckStatus::Running,
            duration_ms: None,
            output_bytes: 0,
            dropped_bytes: 0,
            log_error: false,
        };
        let mut log = Log::new(&self.config.data_dir, &req.run_id, position);
        let mut started = false;
        let execution = async {
            let (write, mut output) = tokio::net::unix::pipe::pipe().map_err(|e| e.to_string())?;
            let write = write.into_blocking_fd().map_err(|e| e.to_string())?;
            // Opened before `intent`, where the daemon looks at the path for the
            // last time, and compared after it: the process starts in the
            // folder that was there then. An error to open it waits for
            // `intent`, whose reason says more.
            let folder = Folder::open(&req.worktree_path).map_err(|e| e.to_string());
            let mut command = tokio::process::Command::new("/bin/sh");
            command.arg("-c").arg(&def.command).stdin(Stdio::null());
            if let Ok(folder) = &folder {
                command.current_dir(folder.cwd(&req.worktree_path));
            }
            command
                .stdout(Stdio::from(write.try_clone().map_err(|e| e.to_string())?))
                .stderr(Stdio::from(write));
            for (k, _) in
                std::env::vars_os().filter(|(k, _)| k.as_encoded_bytes().starts_with(b"ATRIUM_"))
            {
                command.env_remove(k);
            }
            let vars = [
                ("ATRIUM_ROOT", req.root_path.as_os_str().to_owned()),
                ("ATRIUM_WORKTREE", req.worktree_path.as_os_str().to_owned()),
                ("ATRIUM_SHARED_DIR", shared.as_os_str().to_owned()),
                ("HOME", std::env::var_os("HOME").unwrap_or_default()),
            ];
            for (k, v) in &vars[..3] {
                command.env(k, v);
            }
            for (k, v) in &req.config.env {
                command.env(k, expand(v, &vars));
            }
            let owner = ProcessOwner::CheckRun {
                run: req.run_id.clone(),
                worktree: req.worktree_id.clone(),
                slot: permit.slot,
            };
            let mut command = Some(command);
            let mut record = None;
            // Permission, then the record, then the process. `may_start` and
            // the recorder yield, so each round looks at the global pause and
            // the local cancellation again, and the spawn is serialized with
            // the state transitions that can prohibit it.
            let spawned = loop {
                self.wait_unpaused(token).await;
                let (pauses, generation) = {
                    let s = self.state.lock().unwrap();
                    if token.is_cancelled() {
                        break None;
                    }
                    if s.paused {
                        continue;
                    }
                    if let Some(id) = record
                        && permit.pauses == Some(s.pauses)
                    {
                        // What counts is what the closure did, whatever the
                        // answer says: a process that runs is never lost. A
                        // refusal is final (S13), so the check ends as if a
                        // stop had cancelled it.
                        let mut spawned = None;
                        self.recorder.start(id, false, &mut || {
                            if let Some(command) = command.take() {
                                let at = tokio::time::Instant::now();
                                spawned = Some((id, at, self.spawn(command).map(ChildGuard)));
                            }
                        });
                        break spawned;
                    }
                    (s.pauses, s.generation)
                };
                if permit.pauses == Some(pauses) {
                    let id = self.recorder.intent(&owner).await?;
                    let same = match &folder {
                        Ok(folder) => folder.still_at(&req.worktree_path),
                        Err(e) => Err(e.clone()),
                    };
                    if let Err(message) = same {
                        self.recorder.clear(id).await;
                        return Err(message);
                    }
                    record = Some(id);
                    continue;
                }
                // There was a pause since the run was allowed to start, and
                // what `may_start` looks at can have changed meanwhile.
                let decision = tokio::select! {
                    _ = token.cancelled() => continue,
                    decision = self.sink.may_start(&req.run_id, &req.worktree_id, permit.slot, &req.config.sha256) => decision,
                };
                if decision != StartDecision::Start
                    && let Some(id) = record.take()
                {
                    self.recorder.clear(id).await;
                }
                match decision {
                    StartDecision::Start => permit.pauses = Some(pauses),
                    StartDecision::Reject { message } => return Err(message),
                    // Until a `Start` the run keeps its slot, but no record:
                    // nothing of it runs.
                    StartDecision::Hold => {
                        permit.pauses = None;
                        self.wait_woken(generation, token).await;
                    }
                }
            };
            drop(folder);
            let Some((id, spawned_at, spawned)) = spawned else {
                if let Some(id) = record {
                    self.recorder.clear(id).await;
                }
                return Ok((CheckStatus::Cancelled, Cleanup::Verified));
            };
            started = !matches!(&spawned, Err(failure) if failure.cleanup == Cleanup::Verified);
            let mut guard = match spawned {
                Ok(guard) => guard,
                Err(failure) => return Ok(self.record_failed_spawn(id, failure).await),
            };
            let child = &mut guard.0;
            let mut buf = [0u8; 65536];
            // From the spawn, so that a store that hangs in `confirm` gives the
            // check no more time. Nor does it hold up a cancel or a stop. The
            // record then stays without an identity until the group has gone
            // and `clear` removes it.
            let deadline =
                tokio::time::sleep_until(spawned_at + Duration::from_secs(def.timeout_s as u64));
            tokio::pin!(deadline);
            let confirmed = tokio::select! {
                // First, so that the store has the identity whenever it can.
                biased;
                confirmed = self.recorder.confirm(id, &child.identity) => Ok(confirmed),
                _ = token.cancelled() => Err(CheckStatus::Cancelled),
                _ = &mut deadline => Err(CheckStatus::TimedOut),
            };
            let confirm_failed = matches!(confirmed, Ok(Err(_)));
            let status = match confirmed {
                Err(cut_short) => cut_short,
                Ok(Err(e)) => CheckStatus::Error {
                    message: bounded(e),
                },
                Ok(Ok(())) => {
                    let mut eof = false;
                    loop {
                        tokio::select! {
                            biased;
                            _ = token.cancelled() => break CheckStatus::Cancelled,
                            _ = &mut deadline => break CheckStatus::TimedOut,
                            exit = supervise::wait_exited(child) => break match exit { Ok(e) if e.exit_code == Some(0) => CheckStatus::Passed, Ok(e) => CheckStatus::Failed { exit_code: e.exit_code, signal: e.signal }, Err(e) => CheckStatus::Error { message: bounded(e) } },
                            bytes = output.read(&mut buf), if !eof => match bytes { Ok(0) => eof = true, Ok(n) => { log.push(&buf[..n]); self.sink.output(&req.run_id, position, &buf[..n]); }, Err(_) => eof = true }
                        }
                    }
                }
            };
            let stopping = !matches!(status, CheckStatus::Passed | CheckStatus::Failed { .. });
            if stopping {
                let _ = supervise::request_stop(child);
            }
            if stopping && !confirm_failed {
                let stop_deadline = tokio::time::Instant::now() + CHECK_KILL_GRACE;
                let group = supervise::wait_group_exited(child);
                tokio::pin!(group);
                let mut eof = false;
                loop {
                    let changed = self.notify.notified();
                    let deadline = self
                        .state
                        .lock()
                        .unwrap()
                        .shutdown_deadline
                        .map_or(stop_deadline, |shutdown| shutdown.min(stop_deadline));
                    if tokio::time::Instant::now() >= deadline {
                        break;
                    }
                    tokio::select! {
                        biased;
                        _ = tokio::time::sleep_until(deadline) => break,
                        _ = changed => {},
                        _ = &mut group => break,
                        bytes = output.read(&mut buf), if !eof => match bytes {
                            Ok(0) | Err(_) => eof = true,
                            Ok(n) => {
                                log.push(&buf[..n]);
                                self.sink.output(&req.run_id, position, &buf[..n]);
                            }
                        }
                    }
                }
            }
            let cleanup = supervise::terminate(child, Duration::ZERO).await;
            let verified = self.record_cleanup(id, cleanup).await;
            let drain_deadline = tokio::time::Instant::now() + Duration::from_millis(100);
            let mut drained = 0;
            // A detached writer may keep the pipe readable forever. Bound
            // both work and elapsed time, independently of read readiness.
            while drained < 65536 && tokio::time::Instant::now() < drain_deadline {
                let n = match tokio::time::timeout_at(
                    drain_deadline,
                    output.read(&mut buf[..65536 - drained]),
                )
                .await
                {
                    Ok(Ok(n)) => n,
                    _ => break,
                };
                if n == 0 {
                    break;
                }
                log.push(&buf[..n]);
                self.sink.output(&req.run_id, position, &buf[..n]);
                drained += n;
            }
            Ok((status, verified))
        };
        let execution: Result<_, String> = execution.await;
        let cleanup = match execution {
            Ok((status, cleanup)) => {
                result.status = status;
                cleanup
            }
            Err(e) => {
                result.status = CheckStatus::Error {
                    message: bounded(e),
                };
                Cleanup::Verified
            }
        };
        log.finish();
        result.output_bytes = log.total;
        result.dropped_bytes = log.total.saturating_sub(MAX_CHECK_OUTPUT_BYTES);
        result.log_error = log.error;
        result.duration_ms = Some(start.elapsed().as_millis() as u64);
        (result, cleanup, started)
    }
    fn spawn(
        &self,
        command: tokio::process::Command,
    ) -> Result<supervise::SupervisedChild, supervise::SpawnFailure> {
        #[cfg(test)]
        if let Some(failure) = self.spawn_failure.lock().unwrap().take() {
            return Err(failure);
        }
        #[cfg(test)]
        if let Some(act) = self.before_spawn.lock().unwrap().take() {
            act();
        }
        supervise::spawn_recorded(command)
    }

    /// A failed spawn can leave a process that nothing can stop any more
    /// (CR-33): then the record stays, as after any unverified cleanup.
    async fn record_failed_spawn(
        &self,
        id: supervise::ProcessId,
        failure: supervise::SpawnFailure,
    ) -> (CheckStatus, Cleanup) {
        let message = bounded(failure.error);
        match failure.cleanup {
            Cleanup::Verified => self.recorder.clear(id).await,
            Cleanup::Unverified => self.recorder.unverified(id, &message).await,
        }
        (CheckStatus::Error { message }, failure.cleanup)
    }
    async fn record_cleanup(
        &self,
        id: supervise::ProcessId,
        cleanup: io::Result<supervise::Termination>,
    ) -> Cleanup {
        match cleanup {
            Ok(_) => {
                self.recorder.clear(id).await;
                Cleanup::Verified
            }
            Err(e) => {
                self.recorder.unverified(id, &bounded(e)).await;
                Cleanup::Unverified
            }
        }
    }
}
/// A worktree's folder, held open. Whatever takes its place at the path later
/// is another folder, and its inode number isn't given away meanwhile.
struct Folder(fs::File);
impl Folder {
    /// Asks for no permission to read: like `chdir`, a check only needs to be
    /// able to enter the folder.
    fn open(path: &Path) -> io::Result<Self> {
        // On macOS `O_EVTONLY` isn't enough: it still needs the read bit.
        #[cfg(target_os = "macos")]
        const ENTER_ONLY: i32 = libc::O_SEARCH;
        #[cfg(not(target_os = "macos"))]
        const ENTER_ONLY: i32 = libc::O_PATH | libc::O_DIRECTORY;
        OpenOptions::new()
            .read(true)
            .custom_flags(ENTER_ONLY)
            .open(path)
            .map(Self)
    }
    fn is_at(&self, path: &Path) -> io::Result<bool> {
        let (held, found) = (self.0.metadata()?, fs::metadata(path)?);
        Ok((held.dev(), held.ino()) == (found.dev(), found.ino()))
    }
    fn still_at(&self, path: &Path) -> Result<(), String> {
        match self.is_at(path) {
            Ok(true) => Ok(()),
            Ok(false) => Err("the worktree's folder was replaced".into()),
            Err(e) => Err(e.to_string()),
        }
    }
    /// A path that leads to this very folder, for as long as it is held:
    /// through the descriptor on Linux (the child still has it when it changes
    /// its directory), and by device and inode on macOS. A file system without
    /// such paths leaves only `path`.
    fn cwd(&self, path: &Path) -> PathBuf {
        let own = if cfg!(target_os = "macos") {
            self.0
                .metadata()
                .map(|m| format!("/.vol/{}/{}", m.dev(), m.ino()))
        } else {
            Ok(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
        };
        own.map(PathBuf::from)
            .ok()
            .filter(|own| self.is_at(own).unwrap_or(false))
            .unwrap_or_else(|| path.to_owned())
    }
}
fn nofollow() -> i32 {
    libc::O_NOFOLLOW
}

fn ensure_marker(
    marker: &Path,
    expected: &str,
    uid: u32,
    publish: impl Fn(&Path, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    loop {
        match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(marker)
        {
            Ok(mut f) => {
                let metadata = f.metadata()?;
                if !metadata.is_file()
                    || metadata.uid() != uid
                    || metadata.len() != expected.len() as u64
                {
                    return Err(io::Error::other("invalid slot marker"));
                }
                let mut text = String::new();
                std::io::Read::read_to_string(
                    &mut std::io::Read::take(&mut f, expected.len() as u64 + 1),
                    &mut text,
                )?;
                if text != expected {
                    return Err(io::Error::other("slot marker mismatch"));
                }
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                match publish(marker, expected.as_bytes()) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn publish_marker(path: &Path, bytes: &[u8]) -> io::Result<()> {
    publish_marker_with(path, |file| {
        file.write_all(bytes).and_then(|_| file.sync_all())
    })
}
fn publish_marker_with(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    publish_marker_using(path, write, || {
        path.with_file_name(format!(
            ".atrium-slot-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ))
    })
}
fn publish_marker_using(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
    mut next: impl FnMut() -> PathBuf,
) -> io::Result<()> {
    let (temp, mut file) = loop {
        let temp = next();
        match secure_file(&temp, true) {
            Ok(file) => break (temp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    // Only the link's AlreadyExists denotes a competing published marker.
    let result = write(&mut file)
        .map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                io::Error::other(e)
            } else {
                e
            }
        })
        .and_then(|_| fs::hard_link(&temp, path));
    let _ = fs::remove_file(&temp);
    result
}

fn secure_parents(path: &Path) -> io::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut ancestor = absolute
        .parent()
        .ok_or_else(|| io::Error::other("missing slots parent"))?;
    let mut missing = Vec::new();
    let mut resolved = loop {
        match fs::canonicalize(ancestor) {
            Ok(resolved) => break resolved,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                missing.push(
                    ancestor
                        .file_name()
                        .ok_or_else(|| io::Error::other("invalid slots parent"))?
                        .to_owned(),
                );
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| io::Error::other("missing slots ancestor"))?;
            }
            Err(e) => return Err(e),
        }
    };
    for component in missing.into_iter().rev() {
        resolved.push(component);
        secure_dir(&resolved)?;
    }
    resolved.push(
        absolute
            .file_name()
            .ok_or_else(|| io::Error::other("invalid slots root"))?,
    );
    secure_dir(&resolved)?;
    Ok(resolved)
}
fn secure_dir(path: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let m = fs::symlink_metadata(path)?;
            // Keep the peer alive: macOS peer_cred queries LOCAL_PEEREPID,
            // which needs a connected socket even when only the UID is used.
            let (socket, _peer) = tokio::net::UnixStream::pair()?;
            let uid = socket.peer_cred()?.uid();
            if valid_directory(&m, uid) {
                Ok(())
            } else {
                Err(io::Error::other("unsafe directory"))
            }
        }
        Err(e) => Err(e),
    }
}
fn valid_directory(metadata: &fs::Metadata, uid: u32) -> bool {
    metadata.is_dir()
        && !metadata.file_type().is_symlink()
        && metadata.uid() == uid
        && metadata.mode() & 0o022 == 0
}
fn secure_file(path: &Path, new: bool) -> io::Result<fs::File> {
    OpenOptions::new()
        .write(true)
        .create_new(new)
        .mode(0o600)
        .custom_flags(nofollow())
        .open(path)
}
struct Log {
    file: Option<fs::File>,
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total: u64,
    error: bool,
}
impl Log {
    fn new(data: &Path, run: &CheckRunId, position: u32) -> Self {
        let file = (|| {
            let base = data.join("checks");
            secure_dir(&base)?;
            let dir = base.join(&run.0);
            secure_dir(&dir)?;
            secure_file(&dir.join(format!("{position}.log")), true)
        })();
        let error = file.is_err();
        Self {
            file: file.ok(),
            head: Vec::new(),
            tail: VecDeque::new(),
            total: 0,
            error,
        }
    }
    fn push(&mut self, bytes: &[u8]) {
        self.total += bytes.len() as u64;
        let n = bytes
            .len()
            .min(CHECK_OUTPUT_HEAD_BYTES as usize - self.head.len());
        self.head.extend_from_slice(&bytes[..n]);
        self.tail.extend(&bytes[n..]);
        let cap = (MAX_CHECK_OUTPUT_BYTES - CHECK_OUTPUT_HEAD_BYTES) as usize;
        if self.tail.len() > cap {
            self.tail.drain(..self.tail.len() - cap);
        }
    }
    fn finish(&mut self) {
        if let Some(f) = &mut self.file {
            let (a, b) = self.tail.as_slices();
            if f.write_all(&self.head)
                .and_then(|_| f.write_all(a))
                .and_then(|_| f.write_all(b))
                .and_then(|_| f.flush())
                .is_err()
            {
                self.error = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    include!("../tests/support/limits.rs");
    /// Removed also when the test fails.
    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("atrium-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[tokio::test]
    async fn pause_and_resize_barriers_prevent_slot_reservation() {
        let inner = Inner::new(
            RunnerConfig {
                data_dir: PathBuf::new(),
                slots_root: PathBuf::new(),
            },
            Arc::new(Sink),
            Arc::new(Recorder(Mutex::new(vec![]))),
        );
        let workspace = WorkspaceId("workspace".into());
        let req = RunRequest {
            run_id: CheckRunId("queued".into()),
            seq: 1,
            workspace_id: workspace.clone(),
            worktree_id: WorktreeId("worktree".into()),
            thread_id: None,
            worktree_path: PathBuf::new(),
            root_path: PathBuf::new(),
            trigger: CheckTrigger::Manual,
            selected: vec![],
            complete: true,
            config: RunConfig {
                sha256: "snapshot".into(),
                checks: vec![],
                prepare: None,
                env: vec![],
                fail_fast: false,
            },
        };
        inner.state.lock().unwrap().paused = true;
        inner.enqueue(req.clone()).unwrap();
        {
            let mut state = inner.state.lock().unwrap();
            assert_eq!(state.queue.len(), 1);
            assert!(
                state.active.is_empty(),
                "paused work must not even reserve a slot"
            );
            state.queue.clear();
            state.paused = false;
            state.slots.insert(workspace.clone(), 2);
            for slot in 0..2 {
                state.active.insert(
                    CheckRunId(format!("active-{slot}")),
                    (workspace.clone(), slot, CancelToken::default()),
                );
            }
        }
        inner.enqueue(req.clone()).unwrap();
        inner.set_slots(&workspace, 1);
        inner.release(&CheckRunId("active-1".into()));
        {
            let mut state = inner.state.lock().unwrap();
            assert_eq!(
                state.queue.len(),
                1,
                "freeing retired slot 1 must not schedule queued work"
            );
            assert!(!state.active.contains_key(&req.run_id));
            state.queue.clear();
            state.active.clear();
        }
        tokio::time::timeout(EVENT_WAIT, inner.shutdown(Duration::ZERO))
            .await
            .expect("shutdown must finish");
    }

    struct DrainSink {
        token: CancelToken,
        timeout: bool,
        dir: PathBuf,
        output: Mutex<Vec<u8>>,
    }
    impl RunSink for DrainSink {
        fn may_start(
            &self,
            _: &CheckRunId,
            _: &WorktreeId,
            _: u32,
            _: &str,
        ) -> BoxFuture<'_, StartDecision> {
            unreachable!()
        }
        fn updated(&self, _: &CheckRunSummary) -> BoxFuture<'_, Result<(), String>> {
            unreachable!()
        }
        fn fingerprint(&self, _: &WorktreeId, _: &Path) -> BoxFuture<'_, Result<String, String>> {
            unreachable!()
        }
        fn output(&self, _: &CheckRunId, _: u32, bytes: &[u8]) {
            let first = self.output.lock().unwrap().is_empty();
            self.output.lock().unwrap().extend_from_slice(bytes);
            if first {
                fs::write(self.dir.join("release"), "").unwrap();
                let deadline = std::time::Instant::now() + EVENT_WAIT;
                while !self.dir.join("written").exists() {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::yield_now();
                }
                if self.timeout {
                    // Exercise the three-second timeout after known buffered
                    // output, rather than guessing when the child is ready.
                    std::thread::sleep(Duration::from_secs(3));
                } else {
                    self.token.cancel();
                }
            }
        }
    }
    #[tokio::test]
    async fn cancelled_final_drain_keeps_buffered_bytes_and_counts() {
        for mode in ["cancel", "shutdown", "timeout"] {
            let temp = Temp::new("drain");
            let dir = temp.0.clone();
            let token = CancelToken::default();
            let sink = Arc::new(DrainSink {
                token: token.clone(),
                timeout: mode == "timeout",
                dir: dir.clone(),
                output: Mutex::new(vec![]),
            });
            let inner = Inner::new(
                RunnerConfig {
                    data_dir: dir.clone(),
                    slots_root: dir.join("slots"),
                },
                sink.clone(),
                Arc::new(Recorder(Mutex::new(vec![]))),
            );
            inner.state.lock().unwrap().shutdown_deadline = Some(tokio::time::Instant::now());
            inner.state.lock().unwrap().closed = mode == "shutdown";
            let req = RunRequest {
                run_id: CheckRunId("drain".into()),
                seq: 1,
                workspace_id: WorkspaceId("workspace".into()),
                worktree_id: WorktreeId("worktree".into()),
                thread_id: None,
                worktree_path: dir.clone(),
                root_path: dir.clone(),
                trigger: CheckTrigger::Manual,
                selected: vec![],
                complete: true,
                config: RunConfig {
                    sha256: "snapshot".into(),
                    checks: vec![],
                    prepare: None,
                    env: vec![],
                    fail_fast: false,
                },
            };
            let def = CheckDef { name: "test".into(), command: "trap '' TERM; printf first; while [ ! -e release ]; do :; done; head -c 4096 /dev/zero; touch written; while :; do :; done".into(), timeout_s: 60 };
            let mut def = def;
            if mode == "timeout" {
                def.timeout_s = 3;
            }
            let (result, _, started) = inner
                .check(&req, &def, &mut permit(), 0, &dir, &token)
                .await;
            assert_eq!(
                result.status,
                if mode == "timeout" {
                    CheckStatus::TimedOut
                } else {
                    CheckStatus::Cancelled
                }
            );
            assert!(started);
            assert_eq!(result.output_bytes, 4101);
            assert_eq!(result.dropped_bytes, 0);
            assert_eq!(sink.output.lock().unwrap().len(), 4101);
            assert_eq!(
                fs::read(dir.join("checks/drain/0.log")).unwrap().len(),
                4101
            );
        }
    }
    #[test]
    fn leftover_marker_temporary_is_retried() {
        let temp = Temp::new("marker-collision");
        let dir = &temp.0;
        let leftover = dir.join("leftover");
        fs::write(&leftover, "old partial").unwrap();
        let mut candidates = [leftover.clone(), dir.join("fresh")].into_iter();
        publish_marker_using(
            &dir.join("marker"),
            |f| f.write_all(b"complete"),
            || candidates.next().unwrap(),
        )
        .unwrap();
        assert_eq!(fs::read(dir.join("marker")).unwrap(), b"complete");
        assert_eq!(fs::read(leftover).unwrap(), b"old partial");
        assert!(!dir.join("fresh").exists());
        let error = publish_marker_using(
            &dir.join("other"),
            |_| Err(io::ErrorKind::AlreadyExists.into()),
            || dir.join("write-error"),
        )
        .unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(!dir.join("write-error").exists());
    }
    #[test]
    fn existing_marker_needs_no_write_even_on_full_disk() {
        let temp = Temp::new("marker-existing");
        let marker = temp.0.join(".atrium-slot");
        fs::write(&marker, b"valid").unwrap();
        ensure_marker(
            &marker,
            "valid",
            fs::metadata(&marker).unwrap().uid(),
            |_, _| panic!("a valid existing marker must never need a disk write"),
        )
        .unwrap();
    }

    /// The folder at the worktree's path is replaced at the last moment: the
    /// check runs in the one that was looked at, not in the new one.
    #[tokio::test]
    async fn folder_replaced_right_before_the_spawn_is_not_entered() {
        let temp = Temp::new("cwd");
        let dir = temp.0.clone();
        let (tree, moved) = (dir.join("tree"), dir.join("moved"));
        fs::create_dir(&tree).unwrap();
        let recorder = Arc::new(Recorder(Mutex::new(vec![])));
        let inner = Inner::new(
            RunnerConfig {
                data_dir: dir.clone(),
                slots_root: PathBuf::new(),
            },
            Arc::new(Sink),
            recorder.clone(),
        );
        let (from, to) = (tree.clone(), moved.clone());
        *inner.before_spawn.lock().unwrap() = Some(Box::new(move || {
            fs::rename(&from, to).unwrap();
            fs::create_dir(from).unwrap();
        }));
        let (req, def) = (one_check(&tree), touch_ran());
        let (result, cleanup, started) = inner
            .check(&req, &def, &mut permit(), 0, &dir, &CancelToken::default())
            .await;
        assert_eq!(result.status, CheckStatus::Passed);
        assert_eq!(cleanup, Cleanup::Verified);
        assert!(started);
        assert!(moved.join("ran").exists());
        assert!(!tree.join("ran").exists());
        assert_eq!(*recorder.0.lock().unwrap(), vec!["clear"]);
    }

    /// Answers `may_start` from a list. Its `intent` fails unless the last
    /// answer was `Start`, as the daemon's does while a block is there.
    #[derive(Default)]
    struct Asked {
        answers: Mutex<VecDeque<StartDecision>>,
        may: Mutex<bool>,
        events: Mutex<Vec<&'static str>>,
    }
    impl RunSink for Asked {
        fn may_start(
            &self,
            _: &CheckRunId,
            _: &WorktreeId,
            _: u32,
            _: &str,
        ) -> BoxFuture<'_, StartDecision> {
            Box::pin(async {
                self.events.lock().unwrap().push("may_start");
                let answer = self.answers.lock().unwrap().pop_front().unwrap();
                *self.may.lock().unwrap() = answer == StartDecision::Start;
                answer
            })
        }
        fn updated(&self, _: &CheckRunSummary) -> BoxFuture<'_, Result<(), String>> {
            unreachable!()
        }
        fn fingerprint(&self, _: &WorktreeId, _: &Path) -> BoxFuture<'_, Result<String, String>> {
            unreachable!()
        }
        fn output(&self, _: &CheckRunId, _: u32, _: &[u8]) {
            unreachable!()
        }
    }
    impl ProcessRecorder for Asked {
        fn intent(&self, _: &ProcessOwner) -> BoxFuture<'_, Result<supervise::ProcessId, String>> {
            Box::pin(async {
                self.events.lock().unwrap().push("intent");
                if *self.may.lock().unwrap() {
                    Ok(supervise::ProcessId(1))
                } else {
                    Err("blocked".into())
                }
            })
        }
        fn start(&self, _: supervise::ProcessId, _: bool, spawn: &mut dyn FnMut()) -> bool {
            spawn();
            true
        }
        fn confirm(
            &self,
            _: supervise::ProcessId,
            _: &supervise::ProcessIdentity,
        ) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async {
                self.events.lock().unwrap().push("confirm");
                Ok(())
            })
        }
        fn clear(&self, _: supervise::ProcessId) -> BoxFuture<'_, ()> {
            Box::pin(async {
                self.events.lock().unwrap().push("clear");
            })
        }
        fn unverified(&self, _: supervise::ProcessId, _: &str) -> BoxFuture<'_, ()> {
            Box::pin(async {
                self.events.lock().unwrap().push("unverified");
            })
        }
    }
    /// Lets `check` run until it waits for a `wake`. No other step before its
    /// process takes any time with `Asked`.
    async fn waits(mut check: impl Future + Unpin) {
        for _ in 0..3 {
            tokio::select! {
                biased;
                _ = &mut check => panic!("the check must wait"),
                () = tokio::task::yield_now() => {}
            }
        }
    }

    /// The pause came after the run's `Start`, and before this check.
    #[tokio::test]
    async fn pause_before_a_check_asks_before_its_record() {
        for paused in [true, false] {
            let temp = Temp::new("paused-check");
            let dir = temp.0.clone();
            let asked = Arc::new(Asked::default());
            asked
                .answers
                .lock()
                .unwrap()
                .push_back(StartDecision::Start);
            let config = RunnerConfig {
                data_dir: dir.clone(),
                slots_root: PathBuf::new(),
            };
            let inner = Inner::new(config, asked.clone(), asked.clone());
            {
                let mut state = inner.state.lock().unwrap();
                state.paused = paused;
                state.pauses = 1;
            }
            let (req, def) = (one_check(&dir), touch_ran());
            let (token, mut permit) = (CancelToken::default(), permit());
            {
                let mut check = Box::pin(inner.check(&req, &def, &mut permit, 0, &dir, &token));
                if paused {
                    waits(&mut check).await;
                    assert!(asked.events.lock().unwrap().is_empty());
                    inner.wake();
                }
                let (result, cleanup, _) = tokio::time::timeout(EVENT_WAIT, check)
                    .await
                    .expect("the check must finish");
                assert_eq!(result.status, CheckStatus::Passed);
                assert_eq!(cleanup, Cleanup::Verified);
            }
            assert_eq!(
                *asked.events.lock().unwrap(),
                ["may_start", "intent", "confirm", "clear"]
            );
            assert!(dir.join("ran").exists());
            // The run's next check needn't ask again.
            assert_eq!(permit.pauses, Some(1));
        }
    }

    /// Other things wake the runner while the check is still held.
    #[tokio::test]
    async fn held_check_takes_no_record_before_start() {
        for cancel in [false, true] {
            let temp = Temp::new("held-check");
            let dir = temp.0.clone();
            let asked = Arc::new(Asked::default());
            asked.answers.lock().unwrap().extend([
                StartDecision::Hold,
                StartDecision::Hold,
                StartDecision::Start,
            ]);
            let config = RunnerConfig {
                data_dir: dir.clone(),
                slots_root: PathBuf::new(),
            };
            let inner = Inner::new(config, asked.clone(), asked.clone());
            inner.state.lock().unwrap().pauses = 1;
            let (req, def) = (one_check(&dir), touch_ran());
            let (token, mut permit) = (CancelToken::default(), permit());
            let mut check = Box::pin(inner.check(&req, &def, &mut permit, 0, &dir, &token));
            waits(&mut check).await;
            assert_eq!(*asked.events.lock().unwrap(), ["may_start"]);
            inner.wake();
            waits(&mut check).await;
            assert_eq!(*asked.events.lock().unwrap(), ["may_start", "may_start"]);
            if cancel {
                token.cancel();
            } else {
                inner.wake();
            }
            let (result, cleanup, started) = tokio::time::timeout(EVENT_WAIT, check)
                .await
                .expect("the check must finish");
            assert_eq!(cleanup, Cleanup::Verified);
            assert_eq!(started, !cancel);
            assert_eq!(dir.join("ran").exists(), !cancel);
            let mut events = vec!["may_start", "may_start"];
            if cancel {
                assert_eq!(result.status, CheckStatus::Cancelled);
            } else {
                assert_eq!(result.status, CheckStatus::Passed);
                events.extend(["may_start", "intent", "confirm", "clear"]);
            }
            assert_eq!(*asked.events.lock().unwrap(), events);
        }
    }

    /// As for a run that was allowed to start before any pause.
    fn permit() -> Permit {
        Permit {
            slot: 0,
            pauses: Some(0),
        }
    }
    fn touch_ran() -> CheckDef {
        CheckDef {
            name: "test".into(),
            command: "touch ran".into(),
            timeout_s: 60,
        }
    }
    fn one_check(dir: &Path) -> RunRequest {
        RunRequest {
            run_id: CheckRunId("one-check".into()),
            seq: 1,
            workspace_id: WorkspaceId("workspace".into()),
            worktree_id: WorktreeId("worktree".into()),
            thread_id: None,
            worktree_path: dir.to_owned(),
            root_path: dir.to_owned(),
            trigger: CheckTrigger::Manual,
            selected: vec![],
            complete: true,
            config: RunConfig {
                sha256: "snapshot".into(),
                checks: vec![],
                prepare: None,
                env: vec![],
                fail_fast: false,
            },
        }
    }

    #[tokio::test]
    async fn failed_spawn_call_site_preserves_unverified_record() {
        let temp = Temp::new("spawn-hook");
        let dir = temp.0.clone();
        let recorder = Arc::new(Recorder(Mutex::new(vec![])));
        let inner = Inner::new(
            RunnerConfig {
                data_dir: dir.clone(),
                slots_root: PathBuf::new(),
            },
            Arc::new(Sink),
            recorder.clone(),
        );
        let req = RunRequest {
            run_id: CheckRunId("spawn-hook".into()),
            seq: 1,
            workspace_id: WorkspaceId("workspace".into()),
            worktree_id: WorktreeId("worktree".into()),
            thread_id: None,
            worktree_path: dir.clone(),
            root_path: dir.clone(),
            trigger: CheckTrigger::Manual,
            selected: vec![],
            complete: true,
            config: RunConfig {
                sha256: "snapshot".into(),
                checks: vec![],
                prepare: None,
                env: vec![],
                fail_fast: false,
            },
        };
        for cleanup in [Cleanup::Unverified, Cleanup::Verified] {
            *inner.spawn_failure.lock().unwrap() = Some(supervise::SpawnFailure {
                error: io::Error::other("injected"),
                cleanup,
            });
            let (result, actual, started) = inner
                .check(
                    &req,
                    &CheckDef {
                        name: "test".into(),
                        command: "touch MUST_NOT_RUN".into(),
                        timeout_s: 60,
                    },
                    &mut permit(),
                    0,
                    &dir,
                    &CancelToken::default(),
                )
                .await;
            assert!(matches!(result.status, CheckStatus::Error { .. }));
            assert_eq!(actual, cleanup);
            // What can't be verified may have run.
            assert_eq!(started, cleanup == Cleanup::Unverified);
        }
        assert_eq!(*recorder.0.lock().unwrap(), vec!["unverified", "clear"]);
        assert!(!dir.join("MUST_NOT_RUN").exists());
    }
    use super::*;

    #[test]
    fn marker_publication_is_atomic_after_partial_write_failure() {
        let temp = Temp::new("marker");
        let dir = &temp.0;
        let path = dir.join(".atrium-slot");
        let result = publish_marker_with(&path, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("disk full"))
        });
        assert!(result.is_err());
        assert!(!path.exists());
        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
        publish_marker(&path, b"complete").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"complete");
        assert!(publish_marker(&path, b"replacement").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"complete");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    }

    #[test]
    fn environment_expansion_preserves_non_utf8_paths() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let path = OsString::from_vec(b"/cache/\xff".to_vec());
        assert_eq!(
            expand("${HOME}/x", &[("HOME", path)]).as_bytes(),
            b"/cache/\xff/x"
        );
        assert_eq!(nofollow(), libc::O_NOFOLLOW);
    }

    #[test]
    fn directory_validation_refuses_foreign_owner() {
        let metadata = fs::metadata(".").unwrap();
        assert!(!valid_directory(&metadata, metadata.uid().wrapping_add(1)));
    }

    #[test]
    fn environment_substitutions_do_not_expand_inserted_paths() {
        assert_eq!(
            expand(
                "${ATRIUM_ROOT}/${HOME}",
                &[
                    ("ATRIUM_ROOT", "/repo/${HOME}".into()),
                    ("HOME", "/fake-home".into())
                ]
            ),
            "/repo/${HOME}//fake-home"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn real_failed_log_write_sets_error_and_retains_counting() {
        let file = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let mut log = Log {
            file: Some(file),
            head: Vec::new(),
            tail: VecDeque::new(),
            total: 0,
            error: false,
        };
        log.push(b"output survives disk failure");
        log.finish();
        assert!(log.error);
        assert_eq!(log.total, 28);
        log.push(b"more");
        assert_eq!(log.total, 32);
    }

    struct Recorder(Mutex<Vec<String>>);
    impl ProcessRecorder for Recorder {
        fn intent(&self, _: &ProcessOwner) -> BoxFuture<'_, Result<supervise::ProcessId, String>> {
            Box::pin(async { Ok(supervise::ProcessId(1)) })
        }
        fn start(&self, _: supervise::ProcessId, _: bool, spawn: &mut dyn FnMut()) -> bool {
            spawn();
            true
        }
        fn confirm(
            &self,
            _: supervise::ProcessId,
            _: &supervise::ProcessIdentity,
        ) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
        fn clear(&self, _: supervise::ProcessId) -> BoxFuture<'_, ()> {
            Box::pin(async {
                self.0.lock().unwrap().push("clear".into());
            })
        }
        fn unverified(&self, _: supervise::ProcessId, message: &str) -> BoxFuture<'_, ()> {
            assert!(message.len() <= MAX_CHECK_ERROR_BYTES);
            Box::pin(async {
                self.0.lock().unwrap().push("unverified".into());
            })
        }
    }
    struct Sink;
    impl RunSink for Sink {
        fn may_start(
            &self,
            _: &CheckRunId,
            _: &WorktreeId,
            _: u32,
            _: &str,
        ) -> BoxFuture<'_, StartDecision> {
            Box::pin(async { unreachable!() })
        }
        fn updated(&self, _: &CheckRunSummary) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { unreachable!() })
        }
        fn fingerprint(&self, _: &WorktreeId, _: &Path) -> BoxFuture<'_, Result<String, String>> {
            Box::pin(async { unreachable!() })
        }
        fn output(&self, _: &CheckRunId, _: u32, _: &[u8]) {
            unreachable!()
        }
    }
    struct HoldSink {
        entered: tokio::sync::Notify,
        release: Mutex<std::sync::mpsc::Receiver<()>>,
        rows: Mutex<Vec<CheckRunSummary>>,
    }
    impl RunSink for HoldSink {
        fn may_start(
            &self,
            _: &CheckRunId,
            _: &WorktreeId,
            _: u32,
            _: &str,
        ) -> BoxFuture<'_, StartDecision> {
            Box::pin(async {
                self.entered.notify_one();
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(EVENT_WAIT)
                    .expect("test must release may_start");
                StartDecision::Hold
            })
        }
        fn updated(&self, row: &CheckRunSummary) -> BoxFuture<'_, Result<(), String>> {
            self.rows.lock().unwrap().push(row.clone());
            Box::pin(async { Ok(()) })
        }
        fn fingerprint(&self, _: &WorktreeId, _: &Path) -> BoxFuture<'_, Result<String, String>> {
            unreachable!()
        }
        fn output(&self, _: &CheckRunId, _: u32, _: &[u8]) {
            unreachable!()
        }
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn hold_rechecks_cancel_shutdown_and_supersede_under_state_lock() {
        for action in ["cancel", "shutdown", "supersede"] {
            let (release, released) = std::sync::mpsc::channel();
            let sink = Arc::new(HoldSink {
                entered: tokio::sync::Notify::new(),
                release: Mutex::new(released),
                rows: Mutex::new(vec![]),
            });
            let inner = Inner::new(
                RunnerConfig {
                    data_dir: PathBuf::new(),
                    slots_root: PathBuf::new(),
                },
                sink.clone(),
                Arc::new(Recorder(Mutex::new(vec![]))),
            );
            let id = CheckRunId("race".into());
            let (before_lock, reached_lock) = std::sync::mpsc::channel();
            *inner.hold_before_lock.lock().unwrap() = Some(before_lock);
            inner
                .enqueue(RunRequest {
                    run_id: id.clone(),
                    seq: 1,
                    workspace_id: WorkspaceId("workspace".into()),
                    worktree_id: WorktreeId("worktree".into()),
                    thread_id: None,
                    worktree_path: PathBuf::new(),
                    root_path: PathBuf::new(),
                    trigger: CheckTrigger::Manual,
                    selected: vec![],
                    complete: true,
                    config: RunConfig {
                        sha256: "snapshot".into(),
                        checks: vec![],
                        prepare: None,
                        env: vec![],
                        fail_fast: false,
                    },
                })
                .unwrap();
            tokio::time::timeout(EVENT_WAIT, sink.entered.notified())
                .await
                .expect("may_start must be entered");
            {
                let mut state = inner.state.lock().unwrap();
                // Unbounded channels send without waiting for the receiver.
                release.send(()).expect("may_start must receive release");
                reached_lock
                    .recv_timeout(EVENT_WAIT)
                    .expect("Hold must reach the state lock");
                // execute has passed the old token-check point and cannot
                // reacquire state until this action has finished.
                state.active[&id].2.cancel();
                if action == "shutdown" {
                    state.closed = true;
                    state.held.clear();
                }
                if action == "supersede" {
                    state
                        .superseded
                        .insert(id.clone(), CheckRunId("replacement".into()));
                }
            }
            tokio::time::timeout(EVENT_WAIT, async {
                while sink.rows.lock().unwrap().is_empty() {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("cancelled Hold must finish without wake");
            let expected = if action == "supersede" {
                RunOutcome::Superseded {
                    by: CheckRunId("replacement".into()),
                }
            } else {
                RunOutcome::Cancelled
            };
            assert_eq!(
                sink.rows.lock().unwrap()[0].state,
                CheckRunState::Finished { outcome: expected }
            );
            tokio::time::timeout(EVENT_WAIT, inner.shutdown(Duration::ZERO))
                .await
                .expect("shutdown must finish");
        }
    }
    #[tokio::test]
    async fn unverified_cleanup_retires_without_claiming_clear() {
        let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
        let inner = Inner::new(
            RunnerConfig {
                data_dir: PathBuf::new(),
                slots_root: PathBuf::new(),
            },
            Arc::new(Sink),
            recorder.clone(),
        );
        assert_eq!(
            inner
                .record_cleanup(
                    supervise::ProcessId(1),
                    Err(io::Error::other("é".repeat(400)))
                )
                .await,
            Cleanup::Unverified
        );
        assert_eq!(*recorder.0.lock().unwrap(), vec!["unverified"]);
        assert_eq!(
            inner
                .record_cleanup(
                    supervise::ProcessId(2),
                    Ok(supervise::Termination {
                        exit_code: Some(0),
                        killed: false
                    })
                )
                .await,
            Cleanup::Verified
        );
        assert_eq!(*recorder.0.lock().unwrap(), vec!["unverified", "clear"]);

        // CR-33: a failed spawn clears the record only if nothing was started.
        recorder.0.lock().unwrap().clear();
        for cleanup in [Cleanup::Unverified, Cleanup::Verified] {
            let failure = supervise::SpawnFailure {
                error: io::Error::other("é".repeat(400)),
                cleanup,
            };
            let (status, reported) = inner
                .record_failed_spawn(supervise::ProcessId(3), failure)
                .await;
            assert!(matches!(status, CheckStatus::Error { .. }));
            assert_eq!(reported, cleanup);
        }
        assert_eq!(*recorder.0.lock().unwrap(), vec!["unverified", "clear"]);
    }
}
