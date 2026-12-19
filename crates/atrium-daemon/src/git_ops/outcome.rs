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

/// The end of a message, which is where git says why.
fn cut_start(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.len() <= max {
        return text.to_owned();
    }
    let start = text.ceil_char_boundary(text.len() - (max - "…".len()));
    format!("…{}", &text[start..])
}

/// Paths are never cut (S14): one over its cap is left out and counted.
fn conflict(mut paths: Vec<String>, cleaned: bool) -> GitOpOutcome {
    let all = paths.len();
    paths.retain(|p| p.len() <= MAX_PATH_BYTES);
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
                let mut message = cut_start(&stderr_tail, MAX_TEXT_BYTES);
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

/// A hook or a helper may print the URL it was given.
pub(super) fn redact(mut outcome: GitOpOutcome, url: &str) -> GitOpOutcome {
    use GitOpOutcome::*;
    if let Some(range) = userinfo(url)
        && let Failed { message, .. } | Unknown { message } | Refused { message, .. } = &mut outcome
    {
        *message = message.replace(&url[range], "");
    }
    outcome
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
    fn a_hooks_message_loses_the_credentials() {
        let url = "https://me:secret@host/a.git";
        let outcome = GitOpOutcome::Failed {
            message: format!("pre-push {url} said me:secret@ twice"),
            cleaned: false,
        };
        let GitOpOutcome::Failed { message, .. } = redact(outcome, url) else {
            panic!()
        };
        assert_eq!(message, "pre-push https://host/a.git said  twice");
    }

    #[test]
    fn messages_keep_their_end_and_paths_are_counted_not_cut() {
        let text = format!("{}é reason", "é".repeat(MAX_TEXT_BYTES));
        let shown = cut_start(&text, MAX_TEXT_BYTES);
        assert!(shown.starts_with('…') && shown.ends_with("é reason"));
        assert!(shown.len() <= MAX_TEXT_BYTES);
        let mut paths = vec!["x".repeat(MAX_PATH_BYTES + 1), "y".repeat(MAX_PATH_BYTES)];
        paths.extend((0..MAX_CONFLICT_PATHS).map(|i| i.to_string()));
        let GitOpOutcome::Conflict { paths, omitted, .. } = conflict(paths, true) else {
            panic!()
        };
        assert_eq!((paths.len(), omitted), (MAX_CONFLICT_PATHS, 2));
        assert_eq!(paths[0].len(), MAX_PATH_BYTES);
    }
}
