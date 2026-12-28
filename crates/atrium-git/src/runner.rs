use crate::{Git, GitCtx, GitError, outcome::End, patch::Patch};
use atrium_host::{
    inherit::inherit,
    supervise::{
        ProcessId, SupervisedChild, request_stop, spawn_recorded, terminate, terminate_blocking,
        wait_exited, wait_group_exited,
    },
};
use atrium_protocol::limits::{
    COMMAND_DEADLINE, GH_TIMEOUT, GIT_COMMIT_TIMEOUT, GIT_MERGE_TIMEOUT, GIT_PUSH_TIMEOUT,
    GIT_STDERR_TAIL_BYTES, GIT_WORKTREE_TIMEOUT, MAX_GIT_OUTPUT_BYTES,
};
use atrium_protocol::thread::Cleanup;
use std::{
    ffi::OsString,
    os::fd::AsRawFd,
    path::Path,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

/// What becomes of a process's output while it runs. Every byte is fed, so a
/// limit never blocks the process.
pub(crate) trait Collect: Default + Send + 'static {
    fn feed(&mut self, chunk: &[u8]);
}
/// The first `MAX_GIT_OUTPUT_BYTES`.
#[derive(Default)]
pub(crate) struct Output {
    pub bytes: Vec<u8>,
    pub overflow: bool,
}
impl Collect for Output {
    fn feed(&mut self, chunk: &[u8]) {
        let keep = chunk.len().min(MAX_GIT_OUTPUT_BYTES - self.bytes.len());
        self.bytes.extend_from_slice(&chunk[..keep]);
        self.overflow |= keep < chunk.len();
    }
}
/// The last `GIT_STDERR_TAIL_BYTES`.
#[derive(Default)]
struct Tail(Vec<u8>);
impl Collect for Tail {
    fn feed(&mut self, chunk: &[u8]) {
        self.0.extend_from_slice(chunk);
        self.0
            .drain(..self.0.len().saturating_sub(GIT_STDERR_TAIL_BYTES));
    }
}
/// Shared, so what was read is still there if the pipe never closes.
async fn drain(
    mut pipe: impl AsyncRead + Unpin,
    into: Arc<Mutex<impl Collect>>,
) -> std::io::Result<()> {
    let mut chunk = [0; 8192];
    loop {
        match pipe.read(&mut chunk).await? {
            0 => return Ok(()),
            n => into.lock().expect("output").feed(&chunk[..n]),
        }
    }
}

/// What must still hold when a process starts.
type Check = Box<dyn FnOnce() -> Result<(), GitError> + Send>;

/// What a process is given to read, and what it needs to start.
#[derive(Default)]
pub(crate) struct Input {
    pub stdin: Option<Vec<u8>>,
    /// Open in this process alone, and what it starts, under the same number
    /// (`inherited_path`). For a file without a name: nothing of it is left,
    /// however either process ends.
    pub file: Option<std::fs::File>,
    /// Asked after the process was recorded, which can take a while, and right
    /// before it starts. Its error is the answer, and nothing starts.
    pub check: Option<Check>,
}
impl From<Option<Vec<u8>>> for Input {
    fn from(stdin: Option<Vec<u8>>) -> Self {
        Self {
            stdin,
            ..Self::default()
        }
    }
}
/// The path under which a process opens the `Input::file` it was given.
pub(crate) fn inherited_path(file: &std::fs::File) -> String {
    format!("/dev/fd/{}", file.as_raw_fd())
}

struct Guard(Option<SupervisedChild>);
/// How long a call that was cancelled before its process started waits until
/// the record of that process is gone.
const RECORD_CLEAR_TIMEOUT: Duration = Duration::from_secs(2);
// S13 inherits M1's five-second shutdown grace. This covers the entire
// group, including a hook still unwinding after git's leader has exited.
const GIT_STOP_GRACE: Duration = Duration::from_secs(5);
/// How long the output may stay open once the group is gone. A process this
/// program starts at the same moment holds a copy of the pipe until its `exec`,
/// which takes a while on a busy machine; one that left the group may hold it
/// for good.
const OUTPUT_CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = terminate_blocking(&mut child, Duration::ZERO);
        }
    }
}

/// The stable list printed by `git rev-parse --local-env-vars`.
const REPOSITORY_VARIABLES: [&str; 16] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_INTERNAL_SUPER_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];
/// Git leaves these out of that list.
const PATHSPEC_VARIABLES: [&str; 4] = [
    "GIT_LITERAL_PATHSPECS",
    "GIT_GLOB_PATHSPECS",
    "GIT_NOGLOB_PATHSPECS",
    "GIT_ICASE_PATHSPECS",
];
/// For every command except the four whose hooks run as the user's git runs
/// them. `GIT_DIFF_OPTS` would win over `--unified`.
const READ_VARIABLES: [(&str, &str); 4] = [
    ("GIT_LITERAL_PATHSPECS", "1"),
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_DIFF_OPTS", ""),
    ("LC_ALL", "C"),
];

impl Git {
    pub(crate) async fn run(
        &self,
        ctx: &GitCtx,
        cwd: &Path,
        args: &[OsString],
        hooks: bool,
        input: Option<Vec<u8>>,
        env: &[(OsString, OsString)],
    ) -> Result<Output, GitError> {
        let command = self.command(args, hooks);
        let env = variables(hooks, env);
        self.execute(ctx, cwd, command, input.into(), &env, None)
            .await
    }
    /// A patch of one file, parsed as it streams.
    pub(crate) async fn run_patch(
        &self,
        ctx: &GitCtx,
        cwd: &Path,
        args: &[OsString],
        env: &[(OsString, OsString)],
    ) -> Result<Patch, GitError> {
        let command = self.command(args, false);
        let env = variables(false, env);
        self.execute(ctx, cwd, command, Input::default(), &env, None)
            .await
    }
    /// How it ended is known even if its answer is an error. The outer error
    /// says that nothing was started: this changed nothing.
    pub(crate) async fn run_write(
        &self,
        ctx: &GitCtx,
        cwd: &Path,
        args: &[OsString],
        hooks: bool,
        input: Input,
    ) -> Result<(End, Result<Output, GitError>), GitError> {
        let state = Arc::new(AtomicU8::new(0));
        let command = self.command(args, hooks);
        let env = variables(hooks, &[]);
        let result = self
            .execute(ctx, cwd, command, input, &env, Some(state.clone()))
            .await;
        let end = match (state.load(Ordering::SeqCst), &result) {
            (0, Err(_)) => return Err(result.err().expect("an error")),
            (2, _) => End::Zero,
            (3, _) => End::Nonzero,
            _ => End::Interrupted,
        };
        Ok((end, result))
    }
    /// For what undoes or verifies a write that this call has begun, and for
    /// nothing else: its processes say so to `ProcessRecorder::start`, and it
    /// has its own time, without the caller's cancel.
    pub(crate) fn cleaning(&self, ctx: &GitCtx) -> (Self, GitCtx) {
        let mut git = self.owned();
        git.cleanup = true;
        (git, crate::commit::cleanup_ctx(ctx))
    }
    fn command(&self, args: &[OsString], hooks: bool) -> tokio::process::Command {
        let mut command =
            tokio::process::Command::new(self.program.as_deref().unwrap_or(Path::new("git")));
        if !hooks {
            let mut hooks_path = OsString::from("core.hooksPath=");
            hooks_path.push(&self.empty_hooks);
            command
                .arg("-c")
                .arg(hooks_path)
                .args(["-c", "core.fsmonitor=false"]);
        }
        command.args(args);
        command
    }
    pub(crate) async fn execute<C: Collect>(
        &self,
        ctx: &GitCtx,
        cwd: &Path,
        command: tokio::process::Command,
        input: Input,
        env: &[(OsString, OsString)],
        state: Option<Arc<AtomicU8>>,
    ) -> Result<C, GitError> {
        let git = self.owned();
        let cwd = cwd.to_owned();
        let env = env.to_vec();
        operation(ctx, move |ctx| async move {
            git.execute_owned(ctx, &cwd, command, input, &env, state)
                .await
        })
        .await
    }
    /// Clears the record of a process that never started, once `id` is known.
    /// Left behind, it has no identity, and the next start can't tell that
    /// nothing ran. Past the limit the task goes on alone.
    async fn clear_unstarted(&self, id: impl Future<Output = Option<ProcessId>> + Send + 'static) {
        let recorder = self.recorder.clone();
        let clearing = tokio::spawn(async move {
            if let Some(id) = id.await {
                recorder.clear(id).await;
            }
        });
        let _ = tokio::time::timeout(RECORD_CLEAR_TIMEOUT, clearing).await;
    }
    async fn execute_owned<C: Collect>(
        &self,
        mut ctx: GitCtx,
        cwd: &Path,
        mut command: tokio::process::Command,
        input: Input,
        env: &[(OsString, OsString)],
        state: Option<Arc<AtomicU8>>,
    ) -> Result<C, GitError> {
        let argv: Vec<_> = command
            .as_std()
            .get_args()
            .map(|arg| arg.to_str().unwrap_or_default())
            .collect();
        let mut verb = argv.as_slice();
        while let ["-c", _, rest @ ..] = verb {
            verb = rest;
        }
        // A write that ended well is a success even if its output stays open.
        let (limit, write) = match verb {
            _ if command.as_std().get_program() == "gh" => (GH_TIMEOUT, false),
            ["commit", ..] => (GIT_COMMIT_TIMEOUT, true),
            ["push", ..] => (GIT_PUSH_TIMEOUT, true),
            ["merge", ..] => (GIT_MERGE_TIMEOUT, true),
            ["worktree", "add" | "remove", ..] => (GIT_WORKTREE_TIMEOUT, true),
            ["update-ref", ..] => (COMMAND_DEADLINE, true),
            // Of a branch's mark.
            [
                "config",
                "--local",
                "--no-includes",
                "--replace-all" | "--fixed-value",
                ..,
            ] => (COMMAND_DEADLINE, true),
            _ => (COMMAND_DEADLINE, false),
        };
        let push = verb.first() == Some(&"push");
        ctx.deadline = ctx.deadline.min(Instant::now() + limit);
        if Instant::now() >= ctx.deadline {
            return Err(GitError::Deadline);
        }
        if ctx.cancel.is_cancelled() {
            return Err(GitError::Cancelled { cleaned: true });
        }
        for key in REPOSITORY_VARIABLES.iter().chain(&PATHSPEC_VARIABLES) {
            command.env_remove(key);
        }
        command
            .current_dir(cwd)
            .envs(
                self.base_env
                    .iter()
                    .filter(|(key, _)| !PATHSPEC_VARIABLES.iter().any(|name| key == name))
                    .cloned(),
            )
            .envs(env.iter().cloned())
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(if input.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(file) = input.file {
            inherit(&mut command, file);
        }
        let recorder = self.recorder.clone();
        let owner = ctx.owner.clone();
        let mut intent = tokio::spawn(async move { recorder.intent(&owner).await });
        let settled = tokio::select! {
            result = &mut intent => Ok(result),
            _ = ctx.cancel.cancelled() => Err(GitError::Cancelled { cleaned: true }),
            _ = tokio::time::sleep_until(ctx.deadline.into()) => Err(GitError::Deadline),
        };
        let id = match settled {
            Ok(result) => result
                .map_err(|e| GitError::Unknown(e.to_string()))?
                .map_err(GitError::Record)?,
            Err(refused) => {
                self.clear_unstarted(async { intent.await.ok()?.ok() })
                    .await;
                return Err(refused);
            }
        };
        let refused = match input.check.map(|check| check()) {
            Some(Err(error)) => Some(error),
            _ if ctx.cancel.is_cancelled() => Some(GitError::Cancelled { cleaned: true }),
            _ if Instant::now() >= ctx.deadline => Some(GitError::Deadline),
            _ => None,
        };
        if let Some(refused) = refused {
            self.clear_unstarted(std::future::ready(Some(id))).await;
            return Err(refused);
        }
        let mut command = Some(command);
        // Filled by the closure itself: a process that runs is never lost,
        // whatever the recorder answers.
        let mut guard = Guard(None);
        let mut failure = None;
        self.recorder.start(id, self.cleanup, &mut || {
            if let Some(command) = command.take() {
                match spawn_recorded(command) {
                    Ok(child) => guard.0 = Some(child),
                    Err(error) => failure = Some(error),
                }
            }
        });
        if let Some(failure) = failure {
            let uncertain = failure.cleanup == Cleanup::Unverified;
            match failure.cleanup {
                Cleanup::Verified => self.recorder.clear(id).await,
                Cleanup::Unverified => {
                    if let Some(state) = &state {
                        state.store(1, Ordering::SeqCst);
                    }
                    self.recorder
                        .unverified(id, "the process could not be identified after it started")
                        .await;
                }
            }
            if push && uncertain {
                return Err(GitError::Unknown("push may have started".into()));
            }
            return Err(GitError::Spawn(failure.error));
        }
        if guard.0.is_none() {
            self.clear_unstarted(std::future::ready(Some(id))).await;
            return Err(GitError::Cancelled { cleaned: true });
        }
        if let Some(state) = &state {
            state.store(1, Ordering::SeqCst);
        }
        let stdout = Arc::new(Mutex::new(C::default()));
        let stderr = Arc::new(Mutex::new(Tail::default()));
        enum DrainEnd {
            Closed(std::io::Result<()>),
            Cancelled,
            Deadline,
            TimedOut,
        }
        let (reason, ended, pipes) = {
            let child = guard.0.as_mut().expect("child");
            let confirm = tokio::select! {
                result=self.recorder.confirm(id, &child.identity) => result.map_err(GitError::Record),
                _=ctx.cancel.cancelled()=>Err(GitError::Cancelled{cleaned:false}),
                _=tokio::time::sleep_until(ctx.deadline.into())=>Err(GitError::Timeout{cleaned:false}),
            };
            let out = child.child.stdout.take().expect("stdout");
            let err = child.child.stderr.take().expect("stderr");
            let stdin = child.child.stdin.take();
            let writer = async move {
                if let (Some(mut pipe), Some(data)) = (stdin, input.stdin) {
                    let _ = pipe.write_all(&data).await;
                }
            };
            let drains = async {
                let (out, err, ()) = tokio::join!(
                    drain(out, stdout.clone()),
                    drain(err, stderr.clone()),
                    writer
                );
                out.and(err)
            };
            let monitor = async {
                let reason = if let Err(e) = confirm {
                    Some(e)
                } else {
                    tokio::select! {
                        biased;
                        _ = ctx.cancel.cancelled() => Some(GitError::Cancelled { cleaned: false }),
                        _ = tokio::time::sleep_until(ctx.deadline.into()) => Some(GitError::Timeout { cleaned: false }),
                        exit = wait_exited(child) => exit.err().map(GitError::Spawn),
                    }
                };
                // A cancel or a timeout gives the whole group time to remove its
                // locks; `terminate`'s grace is only for the leader. After a
                // natural exit or a failed confirm, what is left is killed at once.
                if matches!(
                    reason,
                    Some(GitError::Cancelled { .. } | GitError::Timeout { .. })
                ) && request_stop(child).is_ok()
                {
                    let _ = tokio::time::timeout(GIT_STOP_GRACE, wait_group_exited(child)).await;
                }
                let ended = terminate(child, Duration::ZERO).await;
                (reason, ended)
            };
            tokio::pin!(drains, monitor);
            let (reason, ended, pipes) = tokio::select! {
                (reason,ended)=&mut monitor => (reason,ended,None),
                pipes=&mut drains => { let (reason,ended)=monitor.await; (reason,ended,Some(pipes)) }
            };
            // Detached descendants are outside process groups, but cannot hold our
            // response open past the command deadline, cancellation, or close cap.
            let pipes = match pipes {
                Some(pipes) => DrainEnd::Closed(pipes),
                None => {
                    let close_at = Instant::now() + OUTPUT_CLOSE_TIMEOUT;
                    let limit = ctx.deadline.min(close_at);
                    tokio::select! {
                        biased;
                        pipes = &mut drains => DrainEnd::Closed(pipes),
                        _ = ctx.cancel.cancelled() => DrainEnd::Cancelled,
                        _ = tokio::time::sleep_until(limit.into()) => {
                            if ctx.deadline <= close_at {
                                DrainEnd::Deadline
                            } else {
                                DrainEnd::TimedOut
                            }
                        }
                    }
                }
            };
            (reason, ended, pipes)
        };
        guard.0.take();
        let ended = match ended {
            Ok(end) => {
                self.recorder.clear(id).await;
                end
            }
            Err(e) => {
                self.recorder.unverified(id, &e.to_string()).await;
                return Err(GitError::Unknown("process cleanup unverified".into()));
            }
        };
        if reason.is_none()
            && let Some(state) = &state
        {
            state.store(
                if ended.exit_code == Some(0) {
                    2
                } else if ended.exit_code.is_some() {
                    3
                } else {
                    1
                },
                Ordering::SeqCst,
            );
        }
        if let Some(reason) = reason {
            if push {
                return Err(GitError::Unknown(
                    "push ended without confirmed success".into(),
                ));
            }
            return Err(reason);
        }
        match pipes {
            DrainEnd::Closed(Ok(())) => (),
            DrainEnd::Closed(Err(error)) if push => {
                return Err(GitError::Unknown(format!("push output failed: {error}")));
            }
            DrainEnd::Closed(Err(error)) => return Err(GitError::Spawn(error)),
            DrainEnd::Cancelled | DrainEnd::Deadline | DrainEnd::TimedOut if write => (),
            DrainEnd::Cancelled => return Err(GitError::Cancelled { cleaned: false }),
            DrainEnd::Deadline => return Err(GitError::Timeout { cleaned: false }),
            DrainEnd::TimedOut => {
                return Err(GitError::Unknown(
                    "output pipe remained open after process exit".into(),
                ));
            }
        }
        if ended.exit_code != Some(0) {
            let stderr = stderr.lock().expect("output");
            return Err(GitError::Failed {
                code: ended.exit_code,
                stderr_tail: cut_tail(&String::from_utf8_lossy(&stderr.0), GIT_STDERR_TAIL_BYTES),
                cleaned: false,
            });
        }
        Ok(std::mem::take(&mut *stdout.lock().expect("output")))
    }
}
/// What a command is given last: `env` wins over what every read gets, and
/// both win over the daemon's environment.
fn variables(hooks: bool, env: &[(OsString, OsString)]) -> Vec<(OsString, OsString)> {
    let pinned = READ_VARIABLES.iter().filter(|_| !hooks);
    pinned
        .map(|(key, value)| (key.into(), value.into()))
        .chain(env.iter().cloned())
        .collect()
}
pub(crate) fn args(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}
pub(crate) async fn operation<T, F, Fut>(ctx: &GitCtx, work: F) -> Result<T, GitError>
where
    T: Send + 'static,
    F: FnOnce(GitCtx) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, GitError>> + Send + 'static,
{
    if ctx.cancel.is_cancelled() {
        return Err(GitError::Cancelled { cleaned: true });
    }
    struct CancelOnDrop(atrium_host::supervise::CancelToken);
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.cancel();
        }
    }
    let caller = ctx.cancel.clone();
    let mut owned = ctx.clone();
    owned.cancel = Default::default();
    let guard = CancelOnDrop(owned.cancel.clone());
    let cancel = owned.cancel.clone();
    let task = tokio::spawn(async move {
        let operation = work(owned);
        tokio::pin!(operation);
        tokio::select! {result=&mut operation=>result,_=caller.cancelled()=>{cancel.cancel();operation.await}}
    });
    let result = task.await.map_err(|e| GitError::Unknown(e.to_string()))?;
    drop(guard);
    result
}
pub(crate) fn cut_tail(s: &str, cap: usize) -> String {
    let mut start = s.len();
    let mut used = 2;
    for (offset, c) in s.char_indices().rev() {
        let size = match c {
            '"' | '\\' | '\u{08}' | '\u{0c}' | '\n' | '\r' | '\t' => 2,
            '\0'..='\u{1f}' => 6,
            c => c.len_utf8(),
        };
        if used + size > cap {
            break;
        }
        used += size;
        start = offset;
    }
    s[start..].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use atrium_host::supervise::{
        CancelToken, ProcessId, ProcessIdentity, ProcessOwner, ProcessRecorder,
    };
    use std::sync::{Arc, Mutex};
    #[tokio::test]
    async fn repository_environment_is_removed_before_base_environment() {
        let dir = tempfile::tempdir().unwrap();
        let git = Git::new(
            None,
            vec![("GIT_INDEX_FILE".into(), "private-index".into())],
            dir.path().into(),
            Arc::new(Recorder::default()),
        );
        let ctx = GitCtx {
            owner: ProcessOwner::Git {
                op: None,
                root: None,
                worktree: None,
                path: dir.path().into(),
            },
            deadline: Instant::now() + Duration::from_secs(30),
            cancel: Default::default(),
        };
        let mut command = tokio::process::Command::new("/usr/bin/env");
        command
            .env("GIT_DIR", "wrong")
            .env("GIT_INDEX_FILE", "wrong")
            .env("GIT_CONFIG_PARAMETERS", "wrong")
            .env("GIT_CONFIG_COUNT", "12");
        let out: Output = git
            .execute(&ctx, dir.path(), command, Input::default(), &[], None)
            .await
            .unwrap();
        let text = String::from_utf8(out.bytes).unwrap();
        assert!(!text.lines().any(|s| s.starts_with("GIT_DIR=")
            || s.starts_with("GIT_CONFIG_PARAMETERS=")
            || s.starts_with("GIT_CONFIG_COUNT=")));
        assert!(text.lines().any(|s| s == "GIT_INDEX_FILE=private-index"));
        assert!(text.lines().any(|s| s == "GIT_TERMINAL_PROMPT=0"));
    }
    #[test]
    fn escaped_stderr_tail_keeps_final_reason() {
        let text = format!("{}FINAL: reason", "\u{0001}".repeat(GIT_STDERR_TAIL_BYTES));
        let tail = cut_tail(&text, GIT_STDERR_TAIL_BYTES);
        assert!(tail.ends_with("FINAL: reason"));
        assert!(serde_json::to_vec(&tail).unwrap().len() <= GIT_STDERR_TAIL_BYTES);
    }
    /// Its intent lasts until `release`, and its clearing takes a moment.
    #[derive(Default)]
    struct Held {
        log: Recorder,
        release: CancelToken,
    }
    impl ProcessRecorder for Held {
        fn intent(
            &self,
            _: &ProcessOwner,
        ) -> atrium_host::BoxFuture<'_, Result<ProcessId, String>> {
            Box::pin(async {
                self.log.0.lock().unwrap().push("intent");
                self.release.cancelled().await;
                Ok(ProcessId(1))
            })
        }
        fn start(&self, id: ProcessId, cleanup: bool, spawn: &mut dyn FnMut()) -> bool {
            self.log.start(id, cleanup, spawn)
        }
        fn confirm(
            &self,
            id: ProcessId,
            identity: &ProcessIdentity,
        ) -> atrium_host::BoxFuture<'_, Result<(), String>> {
            self.log.confirm(id, identity)
        }
        fn clear(&self, id: ProcessId) -> atrium_host::BoxFuture<'_, ()> {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                self.log.clear(id).await;
            })
        }
        fn unverified(&self, id: ProcessId, message: &str) -> atrium_host::BoxFuture<'_, ()> {
            self.log.unverified(id, message)
        }
    }
    impl Held {
        fn logged(&self) -> Vec<&'static str> {
            self.log.0.lock().unwrap().clone()
        }
        async fn until(&self, entry: &str) {
            let seen = async {
                while !self.logged().contains(&entry) {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), seen)
                .await
                .unwrap_or_else(|_| panic!("no {entry}"));
        }
    }
    fn held(dir: &Path, deadline: Duration) -> (Arc<Held>, Git, GitCtx) {
        let recorder = Arc::new(Held::default());
        let program = Some("/bin/sleep".into());
        let git = Git::new(program, vec![], dir.into(), recorder.clone());
        let ctx = GitCtx {
            owner: ProcessOwner::Git {
                op: None,
                root: None,
                worktree: None,
                path: dir.into(),
            },
            deadline: Instant::now() + deadline,
            cancel: CancelToken::default(),
        };
        (recorder, git, ctx)
    }

    /// Issue #67: the daemon may end right after the answer, and a record that
    /// is still there blocks the root at the next start.
    #[tokio::test]
    async fn an_interrupted_intent_is_cleared_before_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        for cancelled in [true, false] {
            let deadline = Duration::from_secs(if cancelled { 60 } else { 1 });
            let (recorder, git, ctx) = held(dir.path(), deadline);
            let argv = args(&["20"]);
            let answer = async {
                let result = git.run(&ctx, dir.path(), &argv, true, None, &[]).await;
                (result, recorder.logged())
            };
            let trigger = async {
                recorder.until("intent").await;
                if cancelled {
                    ctx.cancel.cancel();
                } else {
                    tokio::time::sleep_until(ctx.deadline.into()).await;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                recorder.release.cancel();
            };
            let ((result, logged), ()) = tokio::join!(answer, trigger);
            if cancelled {
                assert!(matches!(result, Err(GitError::Cancelled { cleaned: true })));
            } else {
                assert!(matches!(result, Err(GitError::Deadline)));
            }
            assert_eq!(logged, ["intent", "clear"], "cancelled: {cancelled}");
        }
    }

    #[tokio::test]
    async fn an_intent_that_does_not_settle_holds_the_answer_only_for_a_limit() {
        let dir = tempfile::tempdir().unwrap();
        let (recorder, git, ctx) = held(dir.path(), Duration::from_secs(60));
        let argv = args(&["20"]);
        let trigger = async {
            recorder.until("intent").await;
            ctx.cancel.cancel();
            Instant::now()
        };
        let run = git.run(&ctx, dir.path(), &argv, true, None, &[]);
        let both = async { tokio::join!(run, trigger) };
        let (result, cancelled_at) = tokio::time::timeout(Duration::from_secs(40), both)
            .await
            .expect("the answer comes without the intent");
        assert!(matches!(result, Err(GitError::Cancelled { cleaned: true })));
        assert!(cancelled_at.elapsed() >= RECORD_CLEAR_TIMEOUT);
        assert_eq!(recorder.logged(), ["intent"]);
        // The clearing goes on without the call.
        recorder.release.cancel();
        recorder.until("clear").await;
        assert_eq!(recorder.logged(), ["intent", "clear"]);
    }

    /// The call is cancelled in the moment its intent settles, and the clearing
    /// lasts until `release`.
    #[derive(Default)]
    struct Tied {
        log: Recorder,
        cancel: CancelToken,
        release: CancelToken,
    }
    impl ProcessRecorder for Tied {
        fn intent(
            &self,
            owner: &ProcessOwner,
        ) -> atrium_host::BoxFuture<'_, Result<ProcessId, String>> {
            self.cancel.cancel();
            self.log.intent(owner)
        }
        fn start(&self, id: ProcessId, cleanup: bool, spawn: &mut dyn FnMut()) -> bool {
            self.log.start(id, cleanup, spawn)
        }
        fn confirm(
            &self,
            id: ProcessId,
            identity: &ProcessIdentity,
        ) -> atrium_host::BoxFuture<'_, Result<(), String>> {
            self.log.confirm(id, identity)
        }
        fn clear(&self, id: ProcessId) -> atrium_host::BoxFuture<'_, ()> {
            Box::pin(async move {
                self.release.cancelled().await;
                self.log.clear(id).await;
            })
        }
        fn unverified(&self, id: ProcessId, message: &str) -> atrium_host::BoxFuture<'_, ()> {
            self.log.unverified(id, message)
        }
    }

    /// Either of the two can be seen first, at random, so there are many calls.
    #[tokio::test]
    async fn a_cancel_as_the_intent_settles_waits_only_for_the_limit_too() {
        let dir = tempfile::tempdir().unwrap();
        let mut calls = Vec::new();
        for _ in 0..32 {
            let recorder = Arc::new(Tied::default());
            let (_, _, mut ctx) = held(dir.path(), Duration::from_secs(60));
            ctx.cancel = recorder.cancel.clone();
            let git = Git::new(None, vec![], dir.path().into(), recorder.clone());
            let cwd = dir.path().to_owned();
            let mut command = tokio::process::Command::new("/bin/sleep");
            command.arg("20");
            // Not through `operation`, which would pass the cancel on later.
            let call = tokio::spawn(async move {
                let input = Input::default();
                git.execute_owned::<Output>(ctx, &cwd, command, input, &[], None)
                    .await
            });
            calls.push((recorder, call));
        }
        for (recorder, call) in calls {
            let result = tokio::time::timeout(Duration::from_secs(40), call)
                .await
                .expect("the answer comes before the clearing");
            assert!(matches!(
                result.unwrap(),
                Err(GitError::Cancelled { cleaned: true })
            ));
            assert_eq!(*recorder.log.0.lock().unwrap(), ["intent"]);
            // The clearing goes on without the call.
            recorder.release.cancel();
            let cleared = async {
                while recorder.log.0.lock().unwrap().len() != 2 {
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(20), cleared)
                .await
                .expect("cleared");
            assert_eq!(*recorder.log.0.lock().unwrap(), ["intent", "clear"]);
        }
    }
    #[derive(Default)]
    struct Recorder(Mutex<Vec<&'static str>>, Mutex<Vec<u32>>, bool);
    impl ProcessRecorder for Recorder {
        fn intent(
            &self,
            _: &ProcessOwner,
        ) -> atrium_host::BoxFuture<'_, Result<ProcessId, String>> {
            Box::pin(async {
                self.0.lock().unwrap().push("intent");
                Ok(ProcessId(1))
            })
        }
        fn start(&self, _: ProcessId, _: bool, spawn: &mut dyn FnMut()) -> bool {
            spawn();
            true
        }
        fn confirm(
            &self,
            _: ProcessId,
            identity: &ProcessIdentity,
        ) -> atrium_host::BoxFuture<'_, Result<(), String>> {
            let pid = identity.pid;
            Box::pin(async move {
                self.0.lock().unwrap().push("confirm");
                self.1.lock().unwrap().push(pid);
                if self.2 {
                    Err("forced confirm failure".into())
                } else {
                    Ok(())
                }
            })
        }
        fn clear(&self, _: ProcessId) -> atrium_host::BoxFuture<'_, ()> {
            Box::pin(async {
                self.0.lock().unwrap().push("clear");
            })
        }
        fn unverified(&self, _: ProcessId, _: &str) -> atrium_host::BoxFuture<'_, ()> {
            Box::pin(async {
                self.0.lock().unwrap().push("unverified");
            })
        }
    }
    #[tokio::test]
    async fn supervised_cancellation_deadline_and_record_order() {
        let dir = tempfile::tempdir().unwrap();
        let recorder = Arc::new(Recorder::default());
        let git = Git::new(
            Some("/bin/sleep".into()),
            vec![],
            dir.path().into(),
            recorder.clone(),
        );
        let mut ctx = GitCtx {
            owner: ProcessOwner::Git {
                op: None,
                root: None,
                worktree: None,
                path: dir.path().into(),
            },
            deadline: Instant::now() + Duration::from_secs(60),
            cancel: CancelToken::default(),
        };
        let cancel = ctx.cancel.clone();
        let argv = args(&["30"]);
        let operation = git.run(&ctx, dir.path(), &argv, true, None, &[]);
        let trigger = async {
            while !recorder.0.lock().unwrap().contains(&"confirm") {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            cancel.cancel();
        };
        let (result, ()) = tokio::join!(operation, trigger);
        assert!(matches!(result, Err(GitError::Cancelled { .. })));
        assert_eq!(*recorder.0.lock().unwrap(), ["intent", "confirm", "clear"]);
        ctx.cancel = CancelToken::default();
        ctx.deadline = Instant::now() + Duration::from_secs(1);
        assert!(matches!(
            git.run(&ctx, dir.path(), &args(&["30"]), true, None, &[])
                .await,
            Err(GitError::Timeout { .. })
        ));
        ctx.deadline = Instant::now();
        assert!(matches!(
            git.run(&ctx, dir.path(), &[], true, None, &[]).await,
            Err(GitError::Deadline)
        ));
    }

    /// Writes an executable through a child process, as the integration tests'
    /// `support::executable` does: no write descriptor is left to inherit.
    fn executable(path: &Path, body: &str) {
        let source = path.with_extension("source");
        std::fs::write(&source, body).unwrap();
        let status = std::process::Command::new("install")
            .args(["-m", "700"])
            .args([&source, path])
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// CR-33: a program that can't be started leaves no process, so its record
    /// is cleared, whatever the reason.
    #[tokio::test]
    async fn a_program_that_cannot_start_clears_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let not_executable = dir.path().join("git");
        std::fs::write(&not_executable, "").unwrap();
        for program in [dir.path().join("missing"), not_executable] {
            let recorder = Arc::new(Recorder::default());
            let git = Git::new(Some(program), vec![], dir.path().into(), recorder.clone());
            let ctx = GitCtx {
                owner: ProcessOwner::Git {
                    op: None,
                    root: None,
                    worktree: None,
                    path: dir.path().into(),
                },
                deadline: Instant::now() + Duration::from_secs(60),
                cancel: CancelToken::default(),
            };
            assert!(matches!(
                git.run(&ctx, dir.path(), &[], true, None, &[]).await,
                Err(GitError::Spawn(_))
            ));
            assert_eq!(*recorder.0.lock().unwrap(), ["intent", "clear"]);
        }
    }

    #[tokio::test]
    async fn failed_confirm_terminates_and_clears_the_process() {
        let dir = tempfile::tempdir().unwrap();
        let recorder = Arc::new(Recorder(Mutex::new(vec![]), Mutex::new(vec![]), true));
        let git = Git::new(
            Some("/bin/sleep".into()),
            vec![],
            dir.path().into(),
            recorder.clone(),
        );
        let ctx = GitCtx {
            owner: ProcessOwner::Git {
                op: None,
                root: None,
                worktree: None,
                path: dir.path().into(),
            },
            deadline: Instant::now() + Duration::from_secs(60),
            cancel: Default::default(),
        };
        assert!(matches!(
            git.run(&ctx, dir.path(), &args(&["30"]), true, None, &[])
                .await,
            Err(GitError::Record(_))
        ));
        assert_eq!(*recorder.0.lock().unwrap(), ["intent", "confirm", "clear"]);
        let pid = recorder.1.lock().unwrap()[0];
        assert!(atrium_host::supervise::identify(pid).unwrap().is_none());
        let script = dir.path().join("push-program");
        executable(&script, "#!/bin/sh\nexec sleep 30\n");
        let git = Git::new(Some(script), vec![], dir.path().into(), recorder.clone());
        assert!(matches!(
            git.run(&ctx, dir.path(), &args(&["push"]), true, None, &[])
                .await,
            Err(GitError::Unknown(_))
        ));
        assert_eq!(
            recorder.1.lock().unwrap().len(),
            2,
            "both processes reached confirm"
        );
        let pid = *recorder.1.lock().unwrap().last().unwrap();
        assert!(atrium_host::supervise::identify(pid).unwrap().is_none());
    }

    #[tokio::test]
    async fn drains_keep_bounded_head_and_tail_while_consuming_every_byte() {
        async fn drained<C: Collect>(data: &[u8]) -> C {
            let (mut writer, reader) = tokio::io::duplex(1 << 16);
            let into = Arc::new(Mutex::new(C::default()));
            let write = async {
                writer.write_all(data).await.unwrap();
                drop(writer);
            };
            let (read, ()) = tokio::join!(drain(reader, into.clone()), write);
            read.unwrap();
            std::mem::take(&mut *into.lock().unwrap())
        }
        let data: Vec<_> = (0..MAX_GIT_OUTPUT_BYTES + 10_000)
            .map(|n| (n % 251) as u8)
            .collect();
        let head: Output = drained(&data).await;
        assert!(head.overflow);
        assert!(head.bytes == data[..MAX_GIT_OUTPUT_BYTES]);
        let all: Output = drained(&data[..MAX_GIT_OUTPUT_BYTES]).await;
        assert!(!all.overflow);
        let tail: Tail = drained(&data).await;
        assert!(tail.0 == data[data.len() - GIT_STDERR_TAIL_BYTES..]);
    }

    /// A process that left the group and keeps the output open can't hold the
    /// answer for ever. What git wrote may be incomplete, so it isn't a success.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_detached_process_holding_the_output_does_not_hold_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("leader");
        std::fs::write(dir.path().join("hold"), "").unwrap();
        // The holder ends once `hold` is gone, with the folder at the latest.
        executable(
            &script,
            "#!/bin/sh\nsetsid sh -c ': > held; while [ -e hold ]; do sleep 0.05; done' &\nwhile [ ! -e held ]; do sleep 0.01; done\n",
        );
        let recorder = Arc::new(Recorder::default());
        let git = Git::new(Some(script), vec![], dir.path().into(), recorder.clone());
        let ctx = GitCtx {
            owner: ProcessOwner::Git {
                op: None,
                root: None,
                worktree: None,
                path: dir.path().into(),
            },
            deadline: Instant::now() + Duration::from_secs(60),
            cancel: CancelToken::default(),
        };
        let run = git.run(&ctx, dir.path(), &[], true, None, &[]);
        let result = tokio::time::timeout(Duration::from_secs(40), run)
            .await
            .expect("the answer comes while the output is open");
        assert!(dir.path().join("hold").exists());
        assert!(matches!(result, Err(GitError::Unknown(_))));
        assert_eq!(*recorder.0.lock().unwrap(), ["intent", "confirm", "clear"]);
        // A write's exit status remains authoritative once its group is empty.
        let result = tokio::time::timeout(
            Duration::from_secs(40),
            git.run(&ctx, dir.path(), &args(&["commit"]), true, None, &[]),
        )
        .await
        .expect("bounded write");
        std::fs::remove_file(dir.path().join("hold")).unwrap();
        assert!(
            result.is_ok(),
            "verified exit zero must not depend on pipe closure"
        );
    }
}
