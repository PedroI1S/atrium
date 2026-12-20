//! What an error of `atrium-git` says about an operation, and no more.

use super::*;

pub(super) fn refused(code: ErrorCode, message: &str) -> GitOpOutcome {
    GitOpOutcome::Refused {
        code: match code {
            ErrorCode::Blocked => GitRefusal::Blocked,
            ErrorCode::Busy | ErrorCode::DeadlineExceeded => GitRefusal::Busy,
            ErrorCode::Invalid => GitRefusal::Invalid,
            _ => GitRefusal::Precondition,
        },
        message: cut(message, MAX_TEXT_BYTES),
    }
}

/// Paths are never cut (S14): one over its cap is left out and counted.
fn conflict(mut paths: Vec<String>, cleaned: bool) -> GitOpOutcome {
    let all = paths.len();
    paths.retain(|p| fits(p, MAX_PATH_BYTES));
    paths.truncate(MAX_CONFLICT_PATHS);
    GitOpOutcome::Conflict {
        omitted: (all - paths.len()) as u32,
        paths,
        cleaned,
    }
}

impl Op {
    /// An error before anything that writes was started.
    pub(super) fn untouched(&self, inner: &Inner, error: GitError) -> GitOpOutcome {
        match error {
            GitError::Cancelled { .. } => self.cancelled(inner, true),
            GitError::Deadline | GitError::Timeout { .. } => {
                GitOpOutcome::TimedOut { cleaned: true }
            }
            error => {
                let (code, message) = git_failure(inner, error);
                refused(code, &message)
            }
        }
    }

    /// `clean`: what the caller's own check found. Otherwise only what the
    /// error says was checked.
    pub(super) fn outcome(
        &self,
        inner: &Inner,
        error: GitError,
        clean: Option<bool>,
    ) -> GitOpOutcome {
        let remote = matches!(self.summary.kind, GitOpKind::Push | GitOpKind::PullRequest);
        let is_clean = |checked: bool| clean.unwrap_or(checked);
        match error {
            GitError::Changed(_) => GitOpOutcome::Refused {
                code: GitRefusal::PreviewChanged,
                message: cut(&error.to_string(), MAX_TEXT_BYTES),
            },
            GitError::Invalid(_) => refused(ErrorCode::Invalid, &error.to_string()),
            GitError::HeadMoved
            | GitError::Precondition(_)
            | GitError::NotARepository
            | GitError::NotMainWorktree
            | GitError::VersionTooOld(_) => refused(ErrorCode::Precondition, &error.to_string()),
            GitError::Conflict { paths, cleaned } => conflict(paths, is_clean(cleaned)),
            // `gh` was running: the request may have reached the server. A
            // push says so itself.
            GitError::Cancelled { cleaned: false } | GitError::Timeout { cleaned: false }
                if self.summary.kind == GitOpKind::PullRequest =>
            {
                GitOpOutcome::Unknown {
                    message: "gh was stopped: the pull request may have been created".into(),
                }
            }
            GitError::Cancelled { cleaned } => self.cancelled(inner, is_clean(cleaned)),
            GitError::Timeout { cleaned } => GitOpOutcome::TimedOut {
                cleaned: is_clean(cleaned),
            },
            // Always before a process starts. A push and a pull request have
            // one that writes; a commit may have added its intents already.
            GitError::Deadline => GitOpOutcome::TimedOut {
                cleaned: is_clean(remote),
            },
            GitError::Unknown(message) => GitOpOutcome::Unknown {
                message: cut(&message, MAX_TEXT_BYTES),
            },
            GitError::Failed {
                code,
                stderr_tail,
                cleaned,
            } => {
                // Its end is where git says why.
                let mut message = cut_start(stderr_tail.trim(), MAX_TEXT_BYTES);
                if message.is_empty() {
                    message = match code {
                        Some(code) => format!("exited with {code}"),
                        None => "ended by a signal".into(),
                    };
                }
                GitOpOutcome::Failed {
                    message,
                    cleaned: is_clean(cleaned),
                }
            }
            GitError::Spawn(error)
                if self.summary.kind == GitOpKind::PullRequest
                    && error.kind() == std::io::ErrorKind::NotFound =>
            {
                refused(ErrorCode::Precondition, "gh isn't installed")
            }
            GitError::Record(_) | GitError::Spawn(_) => GitOpOutcome::Failed {
                message: cut(&error.to_string(), MAX_TEXT_BYTES),
                cleaned: is_clean(false),
            },
        }
    }
}

/// The user's credentials in a push URL: where they are in it.
fn userinfo(url: &str) -> Option<std::ops::Range<usize>> {
    let (start, end) = match url.find("://") {
        Some(scheme) => {
            let start = scheme + 3;
            let len = url[start..].find(['/', '?', '#']);
            (start, len.map_or(url.len(), |len| start + len))
        }
        // `user@host:path`; a colon after a slash is part of a local path.
        None => {
            let colon = url.find(':')?;
            if url[..colon].contains('/') {
                return None;
            }
            (0, colon)
        }
    };
    let at = url[start..end].rfind('@')?;
    Some(start..start + at + 1)
}

pub(super) fn url_display(url: &str) -> String {
    let mut shown = url.to_owned();
    if let Some(range) = userinfo(url) {
        shown.replace_range(range, "");
    }
    shown
}

/// For whatever reads or uses a push URL. Git, its hooks and its helpers print
/// the credentials in it in forms of their own, so nothing that they print is
/// shown or stored. What is left is the exit code.
pub(super) fn unprinted(mut error: GitError, doing: &str) -> GitError {
    // Only this one has what git printed.
    if let GitError::Failed {
        code, stderr_tail, ..
    } = &mut error
    {
        let how = match code {
            Some(code) => format!("with exit code {code}"),
            None => "by a signal".into(),
        };
        *stderr_tail = format!("{doing} ended {how}");
    }
    error
}

/// The same for the push itself, with the usual reasons for its exit codes.
pub(super) fn push_failed(error: GitError) -> GitError {
    let usual = match &error {
        GitError::Failed { code: Some(1), .. } => {
            ". Usually the remote has rejected it, or a hook has"
        }
        GitError::Failed {
            code: Some(128), ..
        } => ". Usually the remote can't be reached, or it refuses the sign-in",
        _ => "",
    };
    let mut error = unprinted(error, "git push");
    if let GitError::Failed { stderr_tail, .. } = &mut error {
        stderr_tail.push_str(usual);
        stderr_tail.push_str(". Push in a terminal to see what git says");
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_userinfo_leaves_the_shown_url() {
        for (url, shown) in [
            ("https://me:secret@host/a.git", "https://host/a.git"),
            ("https://me:p@ss@host/a", "https://host/a"),
            ("https://host/@scope/a", "https://host/@scope/a"),
            ("https://token@host", "https://host"),
            ("ssh://git@host:22/a", "ssh://host:22/a"),
            ("git@host:a/b.git", "host:a/b.git"),
            ("file:///srv/a@b/c", "file:///srv/a@b/c"),
            ("/srv/a@b/c:d", "/srv/a@b/c:d"),
        ] {
            assert_eq!(url_display(url), shown);
        }
    }

    #[test]
    fn a_failed_push_says_its_exit_code_and_nothing_that_git_printed() {
        for (code, says) in [
            (Some(1), "rejected"),
            (Some(128), "sign-in"),
            (Some(9), "exit code 9. Push"),
            (None, "by a signal"),
        ] {
            let failed = || GitError::Failed {
                code,
                stderr_tail: "s3cret".into(),
                cleaned: false,
            };
            let push = push_failed(failed()).to_string();
            assert!(push.contains(says) && !push.contains("s3cret"), "{push}");
            let read = unprinted(failed(), "A read").to_string();
            assert!(read.contains("A read ended") && !read.contains("s3cret"));
        }
    }

    /// S14 counts the bytes of the JSON.
    #[test]
    fn messages_keep_their_end_and_are_cut_by_their_json() {
        for long in ["é", "\u{1}", "\"", "a\n"] {
            let text = format!("{}é reason", long.repeat(MAX_TEXT_BYTES));
            let shown = cut_start(&text, MAX_TEXT_BYTES);
            assert!(shown.starts_with('…') && shown.ends_with("é reason"));
            let json = json!(shown).to_string().len();
            assert!((MAX_TEXT_BYTES - 6..=MAX_TEXT_BYTES).contains(&json));
        }
        let whole = "\u{1}".repeat((MAX_TEXT_BYTES - 2) / 6);
        assert_eq!(cut_start(&whole, MAX_TEXT_BYTES), whole);
    }

    #[test]
    fn paths_are_counted_not_cut() {
        // As JSON, so with the quotes and what is escaped.
        let fits = format!("{}\"\\", "y".repeat(MAX_PATH_BYTES - 6));
        assert_eq!(json!(fits).to_string().len(), MAX_PATH_BYTES);
        let mut paths = vec![format!("{fits}x"), fits.clone()];
        paths.extend((0..MAX_CONFLICT_PATHS).map(|i| i.to_string()));
        let GitOpOutcome::Conflict { paths, omitted, .. } = conflict(paths, true) else {
            panic!()
        };
        assert_eq!((paths.len(), omitted), (MAX_CONFLICT_PATHS, 2));
        assert_eq!(paths[0], fits);
    }
}
