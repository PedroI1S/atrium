use crate::{Git, GitCtx, GitError};
use atrium_host::supervise::{
    SupervisedChild, request_stop, spawn_recorded, terminate, terminate_blocking, wait_exited,
    wait_group_exited,
};
use atrium_protocol::limits::{
    COMMAND_DEADLINE, GH_TIMEOUT, GIT_COMMIT_TIMEOUT, GIT_MERGE_TIMEOUT, GIT_PUSH_TIMEOUT,
    GIT_STDERR_TAIL_BYTES, GIT_WORKTREE_TIMEOUT, MAX_GIT_OUTPUT_BYTES,
};
use atrium_protocol::thread::Cleanup;
use std::{
    ffi::OsString,
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

pub(crate) struct Output {
    pub bytes: Vec<u8>,
    pub overflow: bool,
    pub patch_lines: u64,
}
struct Guard(Option<SupervisedChild>);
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
#[cfg(test)]
async fn drain(
    mut pipe: impl AsyncRead + Unpin,
    cap: usize,
    tail: bool,
) -> std::io::Result<Output> {
    drain_shared(&mut pipe, cap, tail, None).await
}
async fn drain_shared(
    mut pipe: impl AsyncRead + Unpin,
    cap: usize,
    tail: bool,
    shared: Option<std::sync::Arc<std::sync::Mutex<Vec<u8>>>>,
) -> std::io::Result<Output> {
    drain_filtered(&mut pipe, cap, tail, shared, None).await
}
async fn drain_filtered(
    mut pipe: impl AsyncRead + Unpin,
    cap: usize,
    tail: bool,
    shared: Option<std::sync::Arc<std::sync::Mutex<Vec<u8>>>>,
    selected: Option<Vec<u8>>,
) -> std::io::Result<Output> {
    let mut bytes = Vec::new();
    let mut overflow = false;
    let mut chunk = [0; 8192];
    let mut patch_lines = 0;
    let mut in_hunk = false;
    let mut prefix = Vec::with_capacity(5);
    let mut old_path = Vec::new();
    let mut section = selected.is_none();
    let mut finish_line = |prefix: &[u8], in_hunk: &mut bool, count: &mut u64| {
        if let Some(selected) = &selected {
            if prefix.starts_with(b"diff ") {
                section = false;
            }
            if let Some(raw) = prefix.strip_prefix(b"--- ") {
                old_path = crate::changes::patch_path(raw);
            }
            if let Some(raw) = prefix.strip_prefix(b"+++ ") {
                let new_path = crate::changes::patch_path(raw);
                let path = if new_path == b"/dev/null" {
                    &old_path
                } else {
                    &new_path
                };
                section = path.get(2..) == Some(selected.as_slice());
            }
        }
        if prefix.starts_with(b"@@ ") {
            *in_hunk = true;
        } else if prefix.starts_with(b"diff ") {
            *in_hunk = false;
        } else if section && *in_hunk && prefix.first().is_some_and(|b| b" +-\\".contains(b)) {
            *count += 1;
        }
    };
    loop {
        let n = pipe.read(&mut chunk).await?;
        if n == 0 {
            if !prefix.is_empty() {
                finish_line(&prefix, &mut in_hunk, &mut patch_lines);
            }
            break;
        }
        for byte in &chunk[..n] {
            if *byte == b'\n' {
                finish_line(&prefix, &mut in_hunk, &mut patch_lines);
                prefix.clear();
            } else if prefix.len()
                < if selected.is_some() {
                    atrium_protocol::limits::MAX_PATH_BYTES * 4 + 16
                } else {
                    5
                }
            {
                prefix.push(*byte);
            }
        }
        overflow |= bytes.len() + n > cap;
        if tail {
            bytes.extend_from_slice(&chunk[..n]);
            if bytes.len() > cap {
                bytes.drain(..bytes.len() - cap);
            }
        } else {
            let keep = n.min(cap.saturating_sub(bytes.len()));
            bytes.extend_from_slice(&chunk[..keep]);
        }
        if let Some(shared) = &shared {
            *shared.lock().expect("output buffer") = bytes.clone();
        }
    }
    Ok(Output {
        bytes,
        overflow,
        patch_lines,
    })
}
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
        self.run_tracked(ctx, cwd, args, hooks, input, env, None)
            .await
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_write(
        &self,
        ctx: &GitCtx,
        cwd: &Path,
        args: &[OsString],
        hooks: bool,
        input: Option<Vec<u8>>,
        env: &[(OsString, OsString)],
    ) -> (crate::outcome::End, Result<Output, GitError>) {
        let state = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
        let result = self
            .run_tracked(ctx, cwd, args, hooks, input, env, Some(state.clone()))
            .await;
        let end = match state.load(std::sync::atomic::Ordering::SeqCst) {
            0 => crate::outcome::End::NotStarted,
            2 => crate::outcome::End::Zero,
            3 => crate::outcome::End::Nonzero,
            _ => crate::outcome::End::Interrupted,
        };
        (end, result)
    }
    #[allow(clippy::too_many_arguments)]
    async fn run_tracked(
        &self,
        ctx: &GitCtx,
        cwd: &Path,
        args: &[OsString],
        hooks: bool,
        input: Option<Vec<u8>>,
        env: &[(OsString, OsString)],
        state: Option<std::sync::Arc<std::sync::atomic::AtomicU8>>,
    ) -> Result<Output, GitError> {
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
        if !hooks {
            command
                .env("GIT_LITERAL_PATHSPECS", "1")
                .env("GIT_OPTIONAL_LOCKS", "0")
                .env("LC_ALL", "C");
        }
        command.args(args);
        let mut command_index = 0;
        while args.get(command_index).is_some_and(|s| s == "-c") {
            command_index += 2;
        }
        let verb = args.get(command_index);
        let limit = match verb.and_then(|v| v.to_str()) {
            Some("commit") => GIT_COMMIT_TIMEOUT,
            Some("push") => GIT_PUSH_TIMEOUT,
            Some("merge") => GIT_MERGE_TIMEOUT,
            Some("worktree") if args.iter().any(|s| s == "add" || s == "remove") => {
                GIT_WORKTREE_TIMEOUT
            }
            _ => COMMAND_DEADLINE,
        };
        let mut bounded = ctx.clone();
        bounded.deadline = bounded.deadline.min(Instant::now() + limit);
        self.execute_tracked(&bounded, cwd, command, input, env, state)
            .await
    }
    pub(crate) async fn execute(
        &self,
        ctx: &GitCtx,
        cwd: &Path,
        command: tokio::process::Command,
        input: Option<Vec<u8>>,
        env: &[(OsString, OsString)],
    ) -> Result<Output, GitError> {
        self.execute_tracked(ctx, cwd, command, input, env, None)
            .await
    }
    async fn execute_tracked(
        &self,
        ctx: &GitCtx,
        cwd: &Path,
        command: tokio::process::Command,
        input: Option<Vec<u8>>,
        env: &[(OsString, OsString)],
        state: Option<std::sync::Arc<std::sync::atomic::AtomicU8>>,
    ) -> Result<Output, GitError> {
        let git = self.owned();
        let cwd = cwd.to_owned();
        let env = env.to_vec();
        operation(ctx, move |ctx| async move {
            git.execute_owned(&ctx, &cwd, command, input, &env, state)
                .await
        })
        .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn execute_owned(
        &self,
        ctx: &GitCtx,
        cwd: &Path,
        mut command: tokio::process::Command,
        input: Option<Vec<u8>>,
        env: &[(OsString, OsString)],
        state: Option<std::sync::Arc<std::sync::atomic::AtomicU8>>,
    ) -> Result<Output, GitError> {
        let argv: Vec<_> = command
            .as_std()
            .get_args()
            .filter_map(|s| s.to_str())
            .collect();
        let mut verb_index = 0;
        while argv.get(verb_index) == Some(&"-c") {
            verb_index += 2;
        }
        let verb = argv.get(verb_index).copied();
        use std::os::unix::ffi::OsStrExt;
        let raw_args: Vec<_> = command.as_std().get_args().collect();
        let selected_patch = (verb == Some("diff"))
            .then(|| {
                raw_args
                    .iter()
                    .position(|v| *v == "--")
                    .and_then(|n| raw_args.get(n + 1))
                    .map(|v| v.as_bytes().to_vec())
            })
            .flatten();
        let push = verb == Some("push");
        let write = matches!(verb, Some("commit" | "merge" | "push" | "update-ref"))
            || (verb == Some("branch") && argv.get(verb_index + 1) == Some(&"--"))
            || (verb == Some("worktree")
                && matches!(argv.get(verb_index + 1), Some(&"add" | &"remove")));
        let mut bounded = ctx.clone();
        if command.as_std().get_program() == "gh" {
            bounded.deadline = bounded.deadline.min(Instant::now() + GH_TIMEOUT);
        }
        let ctx = &bounded;
        if Instant::now() >= ctx.deadline {
            return Err(GitError::Deadline);
        }
        if ctx.cancel.is_cancelled() {
            return Err(GitError::Cancelled { cleaned: true });
        }
        let literal = command
            .as_std()
            .get_envs()
            .any(|(k, v)| k == "GIT_LITERAL_PATHSPECS" && v.is_some());
        // The stable list printed by `git rev-parse --local-env-vars`, plus
        // pathspec controls which Git omits from that list.
        for key in [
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
            "GIT_LITERAL_PATHSPECS",
            "GIT_GLOB_PATHSPECS",
            "GIT_NOGLOB_PATHSPECS",
            "GIT_ICASE_PATHSPECS",
        ] {
            command.env_remove(key);
        }
        command
            .current_dir(cwd)
            .envs(
                self.base_env
                    .iter()
                    .filter(|(k, _)| {
                        ![
                            "GIT_LITERAL_PATHSPECS",
                            "GIT_GLOB_PATHSPECS",
                            "GIT_NOGLOB_PATHSPECS",
                            "GIT_ICASE_PATHSPECS",
                        ]
                        .iter()
                        .any(|s| k == s)
                    })
                    .cloned(),
            )
            .envs(env.iter().cloned())
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if literal {
            command.env("GIT_LITERAL_PATHSPECS", "1");
        }
        let recorder = self.recorder.clone();
        let owner = ctx.owner.clone();
        let mut intent = tokio::spawn(async move { recorder.intent(&owner).await });
        let id = tokio::select! {
            result = &mut intent => result.map_err(|e| GitError::Unknown(e.to_string()))?.map_err(GitError::Record)?,
            _ = ctx.cancel.cancelled() => {
                let recorder = self.recorder.clone();
                tokio::spawn(async move { if let Ok(Ok(id)) = intent.await { recorder.clear(id).await; } });
                return Err(GitError::Cancelled { cleaned: true });
            },
            _ = tokio::time::sleep_until(ctx.deadline.into()) => {
                let recorder = self.recorder.clone();
                tokio::spawn(async move { if let Ok(Ok(id)) = intent.await { recorder.clear(id).await; } });
                return Err(GitError::Deadline);
            }
        };
        if ctx.cancel.is_cancelled() || Instant::now() >= ctx.deadline {
            self.recorder.clear(id).await;
            return Err(if ctx.cancel.is_cancelled() {
                GitError::Cancelled { cleaned: true }
            } else {
                GitError::Deadline
            });
        }
        let child = match spawn_recorded(command) {
            Ok(c) => c,
            Err(failure) => {
                let uncertain = failure.cleanup == Cleanup::Unverified;
                match failure.cleanup {
                    Cleanup::Verified => self.recorder.clear(id).await,
                    Cleanup::Unverified => {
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
        };
        if let Some(state) = &state {
            state.store(1, std::sync::atomic::Ordering::SeqCst);
        }
        let mut guard = Guard(Some(child));
        let stderr = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stderr_drain = stderr.clone();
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
            let drains = async move {
                let writer = async move {
                    if let (Some(mut pipe), Some(data)) = (stdin, input) {
                        let _ = pipe.write_all(&data).await;
                    }
                };
                let (out, err, ()) = tokio::join!(
                    drain_filtered(out, MAX_GIT_OUTPUT_BYTES, false, None, selected_patch),
                    drain_shared(err, GIT_STDERR_TAIL_BYTES, true, Some(stderr_drain)),
                    writer
                );
                (out, err)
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
            // response open forever by retaining a pipe descriptor.
            let pipes = match pipes {
                Some(pipes) => Some(pipes),
                None => tokio::time::timeout(OUTPUT_CLOSE_TIMEOUT, &mut drains)
                    .await
                    .ok(),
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
                std::sync::atomic::Ordering::SeqCst,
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
        let (out, err) = pipes
            .or_else(|| {
                write.then(|| {
                    (
                        Ok(Output {
                            bytes: vec![],
                            overflow: true,
                            patch_lines: 0,
                        }),
                        Ok(Output {
                            bytes: stderr.lock().expect("stderr buffer").clone(),
                            overflow: true,
                            patch_lines: 0,
                        }),
                    )
                })
            })
            .ok_or_else(|| {
                GitError::Unknown("output pipe remained open after process exit".into())
            })?;
        let output_error = |error| {
            if push {
                GitError::Unknown(format!("push output failed: {error}"))
            } else {
                GitError::Spawn(error)
            }
        };
        let out = out.map_err(output_error)?;
        let err = err.map_err(output_error)?;
        if ended.exit_code != Some(0) {
            return Err(GitError::Failed {
                code: ended.exit_code,
                stderr_tail: cut_tail(&String::from_utf8_lossy(&err.bytes), GIT_STDERR_TAIL_BYTES),
                cleaned: false,
            });
        }
        Ok(out)
    }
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
fn cut_tail(s: &str, cap: usize) -> String {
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
        let out = git
            .execute(&ctx, dir.path(), command, None, &[])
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
    #[tokio::test]
    async fn interrupted_intent_finishes_then_clears_without_spawn() {
        struct Slow(Recorder);
        impl atrium_host::supervise::ProcessRecorder for Slow {
            fn intent(
                &self,
                _: &ProcessOwner,
            ) -> atrium_host::BoxFuture<'_, Result<ProcessId, String>> {
                Box::pin(async {
                    self.0.0.lock().unwrap().push("intent");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Ok(ProcessId(1))
                })
            }
            fn confirm(
                &self,
                id: ProcessId,
                p: &ProcessIdentity,
            ) -> atrium_host::BoxFuture<'_, Result<(), String>> {
                self.0.confirm(id, p)
            }
            fn clear(&self, id: ProcessId) -> atrium_host::BoxFuture<'_, ()> {
                self.0.clear(id)
            }
            fn unverified(&self, id: ProcessId, s: &str) -> atrium_host::BoxFuture<'_, ()> {
                self.0.unverified(id, s)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let rec = Arc::new(Slow(Recorder::default()));
        let git = Git::new(
            Some("/bin/sleep".into()),
            vec![],
            dir.path().into(),
            rec.clone(),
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
        let trigger = async {
            while rec.0.0.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
            ctx.cancel.cancel();
        };
        let argv = args(&["20"]);
        let (result, ()) = tokio::join!(git.run(&ctx, dir.path(), &argv, true, None, &[]), trigger);
        assert!(matches!(result, Err(GitError::Cancelled { cleaned: true })));
        tokio::time::timeout(Duration::from_secs(20), async {
            while rec.0.0.lock().unwrap().len() != 2 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("owned intent clears after caller returns");
        assert_eq!(*rec.0.0.lock().unwrap(), ["intent", "clear"]);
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
        for tail in [false, true] {
            let (mut writer, reader) = tokio::io::duplex(64);
            let data: Vec<_> = (0..1000).map(|n| (n % 251) as u8).collect();
            let write = async {
                writer.write_all(&data).await.unwrap();
                drop(writer);
            };
            let (out, ()) = tokio::join!(drain(reader, 100, tail), write);
            let out = out.unwrap();
            assert!(out.overflow);
            assert_eq!(
                out.bytes,
                if tail {
                    data[900..].to_vec()
                } else {
                    data[..100].to_vec()
                }
            );
        }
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

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn leader_exit_still_terminates_descendants_before_clear() {
        struct Adoption(Option<rustix::process::Pid>);
        impl Drop for Adoption {
            fn drop(&mut self) {
                rustix::process::set_child_subreaper(self.0).unwrap();
            }
        }
        let _adoption = Adoption(rustix::process::child_subreaper().unwrap());
        rustix::process::set_child_subreaper(Some(rustix::process::Pid::INIT)).unwrap();
        for delayed_reap in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let script = dir.path().join("leader");
            let descendant = dir.path().join("descendant-script");
            // It waits without a child: only its own pid is reaped below, and
            // another zombie would keep the group from emptying.
            executable(
                &descendant,
                "#!/bin/sh\ntrap 'rm -f group.lock; exit 0' TERM\nmkfifo pipe\nexec 3<>pipe\nprintf ready > group.lock\nwhile :; do read -r _ <&3; done\n",
            );
            executable(
                &script,
                "#!/bin/sh\n./descendant-script &\npid=$!\nwhile [ ! -e group.lock ]; do sleep 0.01; done\nprintf '%s' \"$pid\" > descendant\nexit 0\n",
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
                cancel: Default::default(),
            };
            let reap = async {
                let pid = loop {
                    if let Ok(text) = std::fs::read_to_string(dir.path().join("descendant"))
                        && let Ok(pid) = text.parse::<i32>()
                    {
                        break pid;
                    }
                    tokio::time::sleep(Duration::from_millis(2)).await;
                };
                if delayed_reap {
                    tokio::time::sleep(Duration::from_millis(2400)).await;
                }
                loop {
                    // Reap only the recorded child without blocking the runtime.
                    if rustix::process::waitpid(
                        Some(rustix::process::Pid::from_raw(pid).unwrap()),
                        rustix::process::WaitOptions::NOHANG,
                    )
                    .is_ok_and(|status| status.is_some())
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                pid as u32
            };
            let (result, pid) = tokio::join!(git.run(&ctx, dir.path(), &[], true, None, &[]), reap);
            assert!(
                dir.path().join("group.lock").exists(),
                "after a natural exit the rest of the group is killed at once"
            );
            if delayed_reap {
                assert!(matches!(result, Err(GitError::Unknown(_))));
            } else {
                result.unwrap();
            }
            assert!(atrium_host::supervise::identify(pid).unwrap().is_none());
            assert_eq!(
                *recorder.0.lock().unwrap(),
                [
                    "intent",
                    "confirm",
                    if delayed_reap { "unverified" } else { "clear" }
                ]
            );
        }
    }
}
