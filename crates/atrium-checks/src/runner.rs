use super::*;
use atrium_host::supervise::{self, CancelToken, ProcessOwner};
use atrium_protocol::checks::*;
use atrium_protocol::limits::*;
use atrium_protocol::thread::Cleanup;
use std::collections::{HashMap, HashSet, VecDeque};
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
    shutdown_grace: Option<Duration>,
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
fn expand(value: &str, vars: &[(&str, String)]) -> String {
    let mut remaining = value;
    let mut out = String::new();
    while let Some(start) = remaining.find("${") {
        out.push_str(&remaining[..start]);
        let reference = &remaining[start + 2..];
        let Some(end) = reference.find('}') else {
            out.push_str(&remaining[start..]);
            return out;
        };
        if let Some((_, value)) = vars.iter().find(|(name, _)| *name == &reference[..end]) {
            out.push_str(value);
        } else {
            out.push_str(&remaining[start..start + end + 3]);
        }
        remaining = &reference[end + 1..];
    }
    out.push_str(remaining);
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
        }
        for row in superseded {
            self.state
                .lock()
                .unwrap()
                .held
                .retain(|(id, _)| id != &row.run_id);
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
            drop(s);
            self.close_queued(row);
            return true;
        }
        false
    }
    fn close_queued(self: &Arc<Self>, row: CheckRunSummary) {
        self.state.lock().unwrap().closing += 1;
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
            s.shutdown_grace = Some(grace);
            s.held.clear();
            for (_, _, t) in &s.queue {
                t.cancel();
            }
            for (_, _, t) in s.active.values() {
                t.cancel();
            }
        }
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
        if s.paused {
            if s.closed {
                s.queue.clear();
                self.notify.notify_waiters();
            }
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
            self.state.lock().unwrap().paused = true;
            false
        } else {
            true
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
            if s.paused {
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
        if decision == StartDecision::Hold && !token.is_cancelled() {
            {
                let mut s = self.state.lock().unwrap();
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
            }
            self.notify.notify_waiters();
            self.schedule();
            return;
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
                        if self.state.lock().unwrap().paused {
                            self.release(&req.run_id);
                            return;
                        }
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
        secure_dir(&self.config.slots_root)?;
        secure_dir(&base)?;
        let path = base.join(n.to_string());
        secure_dir(&path)?;
        if fs::symlink_metadata(&path)?.uid() != fs::metadata(&data)?.uid() {
            return Err(io::Error::other("foreign slot owner"));
        }
        let marker = path.join(".atrium-slot");
        let expected = format!("{}\n{}\n", data.display(), workspace.0);
        match secure_file(&marker, true) {
            Ok(mut f) => f.write_all(expected.as_bytes())?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let mut f = OpenOptions::new()
                    .read(true)
                    .custom_flags(
                        nofollow()
                            | if cfg!(target_os = "macos") {
                                0x4
                            } else {
                                0x800
                            },
                    )
                    .open(marker)?;
                let metadata = f.metadata()?;
                if !metadata.is_file() || metadata.len() != expected.len() as u64 {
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
        let start = now();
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
                ("ATRIUM_ROOT", req.root_path.to_string_lossy().into_owned()),
                (
                    "ATRIUM_WORKTREE",
                    req.worktree_path.to_string_lossy().into_owned(),
                ),
                ("ATRIUM_SHARED_DIR", shared.to_string_lossy().into_owned()),
                ("HOME", std::env::var("HOME").unwrap_or_default()),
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
            let mut guard = match supervise::spawn_group(command) {
                Ok(c) => ChildGuard(c),
                Err(e) => {
                    self.recorder.clear(id).await;
                    return Err(e.to_string());
                }
            };
            let child = &mut guard.0;
            let confirmed = self.recorder.confirm(id, &child.identity).await;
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
            let grace = self
                .state
                .lock()
                .unwrap()
                .shutdown_grace
                .unwrap_or(CHECK_KILL_GRACE)
                .min(CHECK_KILL_GRACE);
            if stopping {
                let group = tokio::time::timeout(grace, supervise::wait_group_exited(child));
                tokio::pin!(group);
                let mut eof = false;
                loop {
                    tokio::select! {
                        biased;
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
            while let Ok(Ok(n)) =
                tokio::time::timeout_at(drain_deadline, output.read(&mut buf)).await
            {
                if n == 0 {
                    break;
                }
                log.push(&buf[..n]);
                self.sink.output(&req.run_id, position, &buf[..n]);
            }
            Ok((status, verified))
        };
        let execution = execution.await;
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
        result.duration_ms = Some(now().saturating_sub(start));
        (result, cleanup)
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
    if cfg!(target_os = "macos") {
        0x100
    } else {
        0x20000
    }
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
    }
}
