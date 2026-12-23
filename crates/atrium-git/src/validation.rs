//! Lossless client path decoding. Filesystem and tracked-deletion checks
//! belong to the operation, after decoding and before invoking git.

use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

use atrium_protocol::git::{CommitRequest, DiffContext, FileId};
use atrium_protocol::limits::{MAX_COMMIT_FILES, MAX_COMMIT_MESSAGE_BYTES, MAX_PATH_BYTES};

use crate::GitError;

pub(crate) fn commit_paths(request: &CommitRequest) -> Result<Vec<PathBuf>, GitError> {
    if request.files.is_empty() || request.files.len() > MAX_COMMIT_FILES {
        return Err(GitError::Invalid("invalid commit file count".into()));
    }
    if request.message.len() > MAX_COMMIT_MESSAGE_BYTES {
        return Err(GitError::Invalid("commit message is too large".into()));
    }
    request.files.iter().map(file_path).collect()
}

pub(crate) fn diff_context(context: DiffContext) -> Result<(), GitError> {
    match context {
        DiffContext::Lines { n } if n > 100 => {
            Err(GitError::Invalid("diff context exceeds 100 lines".into()))
        }
        _ => Ok(()),
    }
}

pub(crate) fn file_path(id: &FileId) -> Result<PathBuf, GitError> {
    let encoded = id.0.as_bytes();
    if encoded.is_empty() || encoded.len() > MAX_PATH_BYTES * 2 || !encoded.len().is_multiple_of(2)
    {
        return Err(GitError::Invalid("invalid FileId length".into()));
    }
    let bytes = encoded
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digit = |b| match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                _ => None,
            };
            digit(pair[0])
                .zip(digit(pair[1]))
                .map(|(hi, lo)| hi * 16 + lo)
                .ok_or_else(|| GitError::Invalid("FileId must be lowercase hex".into()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if bytes.contains(&0)
        || bytes.split(|b| *b == b'/').any(|part| {
            part.is_empty() || part == b"." || part == b".." || part.eq_ignore_ascii_case(b".git")
        })
    {
        return Err(GitError::Invalid(
            "FileId must be relative and outside .git".into(),
        ));
    }
    Ok(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    fn id(bytes: &[u8]) -> FileId {
        FileId(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }

    #[test]
    fn literal_and_non_utf8_names_round_trip() {
        for path in [b"-n".as_slice(), b"*", b":(glob)x", b"dir/\xff"] {
            assert_eq!(file_path(&id(path)).unwrap().as_os_str().as_bytes(), path);
        }
    }

    #[test]
    fn malformed_encodings_are_invalid() {
        for encoded in ["", "0", "gg", "FF", "fF", "00"] {
            assert!(matches!(
                file_path(&FileId(encoded.into())),
                Err(GitError::Invalid(_))
            ));
        }
    }

    #[test]
    fn escaping_and_git_metadata_paths_are_invalid() {
        for path in [
            "/absolute",
            "../escape",
            "a/../escape",
            "./a",
            "a/./b",
            "a//b",
            "a/",
            ".git/config",
            "a/.git",
            ".GIT/config",
        ] {
            assert!(
                matches!(file_path(&id(path.as_bytes())), Err(GitError::Invalid(_))),
                "{path}"
            );
        }
    }

    #[test]
    fn path_limit_is_in_decoded_bytes_and_never_truncates() {
        assert_eq!(
            file_path(&id(&vec![b'x'; MAX_PATH_BYTES]))
                .unwrap()
                .as_os_str()
                .len(),
            MAX_PATH_BYTES
        );
        assert!(matches!(
            file_path(&id(&vec![b'x'; MAX_PATH_BYTES + 1])),
            Err(GitError::Invalid(_))
        ));
    }

    #[test]
    fn commit_selection_and_message_limits_are_refused() {
        use atrium_protocol::git::CommitRequest;
        use atrium_protocol::limits::{MAX_COMMIT_FILES, MAX_COMMIT_MESSAGE_BYTES};
        let mut request = CommitRequest {
            files: vec![id(b"file")],
            message: "message".into(),
            expected_head: None,
        };
        assert!(commit_paths(&request).is_ok());
        request.files.clear();
        assert!(matches!(commit_paths(&request), Err(GitError::Invalid(_))));
        request.files = vec![id(b"file"); MAX_COMMIT_FILES + 1];
        assert!(matches!(commit_paths(&request), Err(GitError::Invalid(_))));
        request.files = vec![id(b"file")];
        request.message = "x".repeat(MAX_COMMIT_MESSAGE_BYTES);
        assert!(commit_paths(&request).is_ok());
        request.message.push('x');
        assert!(matches!(commit_paths(&request), Err(GitError::Invalid(_))));
    }

    #[test]
    fn context_limit_is_refused_without_truncation() {
        use atrium_protocol::git::DiffContext;
        assert!(diff_context(DiffContext::Full).is_ok());
        assert!(diff_context(DiffContext::Lines { n: 100 }).is_ok());
        assert!(matches!(
            diff_context(DiffContext::Lines { n: 101 }),
            Err(GitError::Invalid(_))
        ));
    }
}
