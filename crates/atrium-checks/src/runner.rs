use super::*;
use atrium_host::supervise::{self, CancelToken, ProcessOwner};
use atrium_protocol::checks::*;
use atrium_protocol::limits::*;
use atrium_protocol::thread::Cleanup;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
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
}
#[derive(Default)]
struct State {
    queue: VecDeque<(RunRequest, CheckRunSummary, CancelToken)>,
    active: HashMap<CheckRunId, (WorkspaceId, u32, CancelToken)>,
    slots: HashMap<WorkspaceId, u32>,
    paused: bool,
    closed: bool,
    generation: u64,
    shutdown_deadline: Option<tokio::time::Instant>,
    closing: usize,
    held: HashSet<(CheckRunId, u32)>,
    starting: HashMap<CheckRunId, RunRequest>,
    superseded: HashMap<CheckRunId, CheckRunId>,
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
    async fn execute(
        self: Arc<Self>,
        req: RunRequest,
        mut row: CheckRunSummary,
        token: CancelToken,
        slot: u32,
        generation: u64,
    ) {
        {
            let mut s = self.state.lock().unwrap();
            if s.paused && !s.closed && !token.is_cancelled() {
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
                return;
            }
        }
        let decision = if token.is_cancelled() {
            StartDecision::Start
        } else {
            tokio::select! {
                _ = token.cancelled() => StartDecision::Start,
                decision = self.sink.may_start(&req.run_id, &req.worktree_id, slot, &req.config.sha256) => decision,
            }
        };
        if decision == StartDecision::Hold {
            {
                let mut s = self.state.lock().unwrap();
                if !token.is_cancelled() && !s.closed {
                    s.active.remove(&req.run_id);
                    s.starting.remove(&req.run_id);
                    if generation == s.generation {
                        s.held.insert((req.run_id.clone(), slot));
                    }
                    let index = s
                        .queue
                        .iter()
                        .position(|(r, _, _)| r.seq > req.seq)
                        .unwrap_or(s.queue.len());
                    s.queue.insert(index, (req, row, token));
                    drop(s);
                    self.notify.notify_waiters();
                    self.schedule();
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
                Ok(shared) => {
                    let before = self
                        .sink
                        .fingerprint(&req.worktree_id, &req.worktree_path)
                        .await
                        .ok();
                    self.state.lock().unwrap().starting.remove(&req.run_id);
                    row.slot = Some(slot);
                    row.started_at_ms = Some(now());
                    row.state = CheckRunState::Running { position: 0 };
                    if !self.persist(&row).await {
                        self.release(&req.run_id);
                        return;
                    }
                    let mut outcome = RunOutcome::Passed;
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
                        let (result, cleanup) = self
                            .check(&req, def, slot, position as u32, &shared, &token)
                            .await;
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
                    let after = self
                        .sink
                        .fingerprint(&req.worktree_id, &req.worktree_path)
                        .await
                        .ok();
                    row.changed_during_run = before.zip(after).map(|(a, b)| a != b);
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
        let base = self.config.slots_root.join(&hash[..12]);
        secure_parents(&self.config.slots_root)?;
        secure_dir(&base)?;
        let path = base.join(n.to_string());
        secure_dir(&path)?;
        if fs::symlink_metadata(&path)?.uid() != fs::metadata(&data)?.uid() {
            return Err(io::Error::other("foreign slot owner"));
        }
        let marker = path.join(".atrium-slot");
        let expected = format!("{}\n{}\n", data.display(), workspace.0);
        match publish_marker(&marker, expected.as_bytes()) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let mut f = OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(marker)?;
                let metadata = f.metadata()?;
                if !metadata.is_file()
                    || metadata.uid() != fs::metadata(&data)?.uid()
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
            }
            Err(e) => return Err(e),
        }
        Ok(path)
    }
    async fn check(
        &self,
        req: &RunRequest,
        def: &CheckDef,
        slot: u32,
        position: u32,
        shared: &Path,
        token: &CancelToken,
    ) -> (CheckResult, Cleanup) {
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
        let execution = async {
            let (write, mut output) = tokio::net::unix::pipe::pipe().map_err(|e| e.to_string())?;
            let write = write.into_blocking_fd().map_err(|e| e.to_string())?;
            let mut command = tokio::process::Command::new("/bin/sh");
            command
                .arg("-c")
                .arg(&def.command)
                .current_dir(&req.worktree_path)
                .stdin(Stdio::null());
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
            let id = self
                .recorder
                .intent(&ProcessOwner::CheckRun {
                    run: req.run_id.clone(),
                    worktree: req.worktree_id.clone(),
                    slot,
                })
                .await?;
            // Recorder callbacks yield too. Revalidate the global pause and
            // local cancellation after intent, and serialize spawn with the
            // state transitions that can prohibit it.
            let mut command = Some(command);
            let spawned = loop {
                self.wait_unpaused(token).await;
                let ready = {
                    let s = self.state.lock().unwrap();
                    if token.is_cancelled() {
                        Some(None)
                    } else if s.paused {
                        None
                    } else {
                        Some(Some(supervise::spawn_recorded(command.take().unwrap())))
                    }
                };
                if let Some(spawned) = ready {
                    break spawned;
                }
            };
            let Some(spawned) = spawned else {
                self.recorder.clear(id).await;
                return Ok((CheckStatus::Cancelled, Cleanup::Verified));
            };
            let mut guard = match spawned {
                Ok(c) => ChildGuard(c),
                Err(failure) => return Ok(self.record_failed_spawn(id, failure).await),
            };
            let child = &mut guard.0;
            let confirmed = self.recorder.confirm(id, &child.identity).await;
            let confirm_failed = confirmed.is_err();
            let mut buf = [0u8; 65536];
            let deadline = tokio::time::sleep(Duration::from_secs(def.timeout_s as u64));
            tokio::pin!(deadline);
            let status = if let Err(e) = confirmed {
                CheckStatus::Error {
                    message: bounded(e),
                }
            } else {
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
            while drained < 65536
                && tokio::time::Instant::now() < drain_deadline
                && !token.is_cancelled()
            {
                let n = tokio::select! {
                    biased;
                    _ = token.cancelled() => break,
                    bytes = tokio::time::timeout_at(drain_deadline, output.read(&mut buf[..65536 - drained])) => match bytes { Ok(Ok(n)) => n, _ => break },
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
        (result, cleanup)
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
fn nofollow() -> i32 {
    libc::O_NOFOLLOW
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
    let temp = path.with_file_name(format!(
        ".atrium-slot-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut file = secure_file(&temp, true)?;
    let result = write(&mut file).and_then(|_| fs::hard_link(&temp, path));
    let removed = fs::remove_file(&temp);
    result.and(removed)
}

fn secure_parents(path: &Path) -> io::Result<()> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let (socket, _) = tokio::net::UnixStream::pair()?;
    let uid = socket.peer_cred()?.uid();
    // The filesystem root's owner is the system owner, including inside
    // a user namespace. System ancestors may precede the user's cache.
    let system_uid = fs::metadata("/")?.uid();
    let mut part = PathBuf::new();
    for component in absolute.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err(io::Error::other("parent traversal in slots path"));
        }
        part.push(component);
        match fs::symlink_metadata(&part) {
            Ok(m)
                if m.is_dir()
                    && !m.file_type().is_symlink()
                    && (m.uid() == uid || m.uid() == system_uid)
                    && (m.mode() & 0o022 == 0
                        || m.uid() == system_uid && m.mode() & 0o1000 != 0) => {}
            Ok(_) => return Err(io::Error::other("unsafe slot ancestor")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => secure_dir(&part)?,
            Err(e) => return Err(e),
        }
    }
    secure_dir(path)
}
fn secure_dir(path: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let m = fs::symlink_metadata(path)?;
            let (socket, _) = tokio::net::UnixStream::pair()?;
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
    use super::*;

    #[test]
    fn marker_publication_is_atomic_after_partial_write_failure() {
        let dir = std::env::temp_dir().join(format!("atrium-marker-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join(".atrium-slot");
        let result = publish_marker_with(&path, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("disk full"))
        });
        assert!(result.is_err());
        assert!(!path.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        publish_marker(&path, b"complete").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"complete");
        assert!(publish_marker(&path, b"replacement").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"complete");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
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
            Box::pin(async { unreachable!() })
        }
        fn confirm(
            &self,
            _: supervise::ProcessId,
            _: &supervise::ProcessIdentity,
        ) -> BoxFuture<'_, Result<(), String>> {
            Box::pin(async { unreachable!() })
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
        release: std::sync::Barrier,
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
                self.release.wait();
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
            let sink = Arc::new(HoldSink {
                entered: tokio::sync::Notify::new(),
                release: std::sync::Barrier::new(2),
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
            sink.entered.notified().await;
            {
                let mut state = inner.state.lock().unwrap();
                sink.release.wait();
                // Hold has returned, but execute cannot reacquire state.
                std::thread::sleep(Duration::from_millis(25));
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
            tokio::time::timeout(Duration::from_secs(1), async {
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
            inner.shutdown(Duration::ZERO).await;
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
