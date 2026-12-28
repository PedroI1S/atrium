use crate::{Git, GitCtx, GitError, PushSpec, runner::args};
use atrium_protocol::limits::{MAX_PATH_BYTES, MAX_REF_BYTES, MAX_REMOTE_NAME_BYTES};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};
fn pre(s: &str) -> GitError {
    GitError::Precondition(s.into())
}
pub(crate) fn url_valid(url: &str) -> bool {
    !url.is_empty()
        && url.len() <= MAX_PATH_BYTES
        && !url.starts_with('-')
        && !url.chars().any(char::is_control)
        && !url.starts_with("ext::")
        && !url.starts_with("fd::")
}
fn split_once(bytes: &[u8], at: u8) -> Option<(&[u8], &[u8])> {
    let n = bytes.iter().position(|b| *b == at)?;
    Some((&bytes[..n], &bytes[n + 1..]))
}
/// The local ref that a fetch refspec stores `reference` in. A negative
/// refspec has no `:`, and git doesn't heed it when it pushes to a URL.
fn fetched_into(refspec: &[u8], reference: &str) -> Option<OsString> {
    let refspec = refspec.strip_prefix(b"+").unwrap_or(refspec);
    let (from, to) = split_once(refspec, b':')?;
    if to.is_empty() {
        return None;
    }
    let reference = reference.as_bytes();
    let written = match (split_once(from, b'*'), split_once(to, b'*')) {
        (Some((start, end)), Some((before, after))) => {
            let name = reference.strip_prefix(start)?.strip_suffix(end)?;
            [before, name, after].concat()
        }
        _ => (from == reference).then(|| to.to_vec())?,
    };
    Some(OsString::from_vec(written))
}
impl Git {
    pub(crate) async fn push_spec_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        remote: Option<&str>,
    ) -> Result<PushSpec, GitError> {
        let branch = self
            .branch(ctx, wt)
            .await?
            .ok_or_else(|| pre("detached HEAD"))?;
        self.check_branch(ctx, wt, &branch).await?;
        let dest_ref = format!("refs/heads/{branch}");
        if dest_ref.len() > MAX_REF_BYTES {
            return Err(GitError::Invalid(format!(
                "the branch name is too long to push: with refs/heads/ it has more than \
                 {MAX_REF_BYTES} bytes"
            )));
        }
        let commit = self
            .head(ctx, wt)
            .await?
            .ok_or_else(|| pre("unborn HEAD"))?;
        let remote = match remote {
            Some(s) => s.to_owned(),
            None => self
                .config(ctx, wt, &["--get", &format!("branch.{branch}.remote")])
                .await?
                .unwrap_or_else(|| "origin".into()),
        };
        if remote.len() > MAX_REMOTE_NAME_BYTES {
            return Err(GitError::Invalid("remote name too large".into()));
        }
        if remote.is_empty()
            || remote.starts_with('-')
            || !remote
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(pre("invalid configured remote"));
        }
        let remotes = self.listing(ctx, wt, &["remote"], None, &vec![]).await?;
        let remotes: HashSet<_> = remotes.split(|b| *b == b'\n').collect();
        if !remotes.contains(remote.as_bytes()) {
            return Err(pre("remote is not configured"));
        }
        if let Some(value) = self
            .config(
                ctx,
                wt,
                &["--type=bool", "--get", &format!("remote.{remote}.mirror")],
            )
            .await?
            && !["false", "no", "off", "0", ""].contains(&value.to_ascii_lowercase().as_str())
        {
            return Err(pre("mirror remote refused"));
        }
        let urls = self
            .text(ctx, wt, &["remote", "get-url", "--push", "--all", &remote])
            .await?;
        let urls: Vec<_> = urls.split('\n').collect();
        if urls.len() != 1 || !url_valid(urls[0]) {
            return Err(pre("remote must have one safe push URL"));
        }
        let url = urls[0].to_owned();
        let keys = self
            .config_list(ctx, wt, &["--name-only", "--get-regexp", "^remote\\."])
            .await?;
        // Not every remote has a section of its name: `remote..url` makes one
        // that is named `.url`.
        let named = |key: &[u8]| {
            key.strip_prefix(b"remote.")
                .and_then(|key| key.strip_prefix(url.as_bytes()))
                .and_then(|key| key.strip_prefix(b"."))
                .is_some_and(|variable| !variable.contains(&b'.'))
        };
        if remotes.contains(url.as_bytes()) || keys.split(|b| *b == b'\n').any(named) {
            return Err(pre("expanded push URL names a configured remote"));
        }
        for directory in ["remotes", "branches"] {
            let location = self
                .text(
                    ctx,
                    wt,
                    &[
                        "rev-parse",
                        "--path-format=absolute",
                        "--git-path",
                        &format!("{directory}/{url}"),
                    ],
                )
                .await?;
            // Where this may not look, `rev-parse` has failed already.
            if std::fs::symlink_metadata(location).is_ok() {
                return Err(pre("expanded push URL names a legacy remote"));
            }
        }
        let argv = [
            "--null",
            "--get-regexp",
            "^url\\..*\\.(insteadof|pushinsteadof)$",
        ];
        for record in self
            .config_list(ctx, wt, &argv)
            .await?
            .split(|b| *b == b'\0')
        {
            // An empty value is a prefix too: git puts the base before every
            // URL.
            if let Some((_, value)) = split_once(record, b'\n')
                && url.as_bytes().starts_with(value)
            {
                return Err(pre("expanded push URL is not a fixed point"));
            }
        }
        let tracking = format!("refs/remotes/{remote}/{branch}");
        let remote_tip = self
            .optional(
                ctx,
                wt,
                &["rev-parse", "--verify", "--end-of-options", &tracking],
            )
            .await?;
        let commits = if let Some(tip) = &remote_tip {
            self.optional(
                ctx,
                wt,
                &["rev-list", "--count", &format!("{tip}..{commit}")],
            )
            .await?
            .and_then(|s| s.parse().ok())
        } else {
            None
        };
        let spec = PushSpec {
            dest_ref,
            branch,
            commit,
            remote,
            url,
            remote_tip,
            commits,
        };
        // Last, so that `push` starts git right after it.
        self.refuse_symbolic_tracking(ctx, wt, &tracking, &spec, &remotes)
            .await?;
        Ok(spec)
    }
    /// Newer git writes a tracking ref as part of `git push <url>`, through a
    /// symbolic one too, and has no option against it: the one that a fetch
    /// refspec names, of a remote with this push URL. That needn't be the
    /// chosen remote, nor `tracking`, which Atrium writes.
    async fn refuse_symbolic_tracking(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        tracking: &str,
        spec: &PushSpec,
        remotes: &HashSet<&[u8]>,
    ) -> Result<(), GitError> {
        self.refuse_symbolic(ctx, wt, tracking).await?;
        let argv = ["--null", "--get-regexp", r"^remote\..*\.fetch$"];
        let refspecs = self.config_list(ctx, wt, &argv).await?;
        // The remotes asked so far, and whether git may take their refspecs.
        let mut matching = HashMap::from([(spec.remote.as_bytes(), true)]);
        for record in refspecs.split(|b| *b == b'\0') {
            let Some((key, refspec)) = split_once(record, b'\n') else {
                continue;
            };
            let Some(written) = fetched_into(refspec, &spec.dest_ref) else {
                continue;
            };
            if written == tracking {
                continue;
            }
            let Some(remote) = key
                .strip_prefix(b"remote.")
                .and_then(|key| key.strip_suffix(b".fetch"))
            else {
                continue;
            };
            // Git reads `remote..fetch` as a setting of the remote `.fetch`.
            let remote = if remote.is_empty() { b".fetch" } else { remote };
            // It takes no name that starts with `/` for a remote, and ignores
            // what is configured under it.
            if !remotes.contains(remote) {
                continue;
            }
            let matches = match matching.get(remote) {
                Some(matches) => *matches,
                None => {
                    let matches = self.pushes_to(ctx, wt, remote, &spec.url).await?;
                    matching.insert(remote, matches);
                    matches
                }
            };
            if matches {
                self.refuse_symbolic(ctx, wt, &written).await?;
            }
        }
        Ok(())
    }
    /// Whether this is one of the remote's push URLs, byte for byte, as git
    /// compares them.
    async fn pushes_to(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        remote: &[u8],
        url: &str,
    ) -> Result<bool, GitError> {
        let listed = |urls: &[u8]| {
            urls.split(|b| *b == b'\n')
                .any(|line| line == url.as_bytes())
        };
        let all = self.push_urls(ctx, wt, remote, &["--all"]).await?;
        if !listed(&all) {
            return Ok(false);
        }
        // A URL can have line breaks, but `url` has none. Git prints the first
        // one alone without `--all`, so that one is compared whole. In the
        // others, a line that is equal counts.
        let first = self.push_urls(ctx, wt, remote, &[]).await?;
        Ok(match all.strip_prefix(&*first) {
            Some(others) => first.strip_suffix(b"\n") == Some(url.as_bytes()) || listed(others),
            None => true,
        })
    }
    async fn push_urls(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        remote: &[u8],
        all: &[&str],
    ) -> Result<Vec<u8>, GitError> {
        let mut argv = args(&[&["remote", "get-url", "--push"], all, &["--"]].concat());
        argv.push(OsStr::from_bytes(remote).into());
        let out = self.run(ctx, wt, &argv, false, None, &[]).await?;
        if out.overflow {
            return Err(pre("the list of a remote's push URLs is too large"));
        }
        Ok(out.bytes)
    }
    pub(crate) async fn push_impl(
        &self,
        ctx: &GitCtx,
        wt: &Path,
        spec: &PushSpec,
    ) -> Result<bool, GitError> {
        let current = self
            .push_spec(ctx, wt, Some(&spec.remote))
            .await
            .map_err(|e| crate::commit::cleaned(e, true))?;
        if current != *spec {
            return Err(GitError::Changed("push"));
        }
        let argv = args(&[
            "-c",
            "push.pushOption=",
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            "--",
            &spec.url,
            &format!("{}:{}", spec.commit, spec.dest_ref),
        ]);
        match self.run(ctx, wt, &argv, true, None, &[]).await {
            Ok(_) => (),
            Err(GitError::Cancelled { cleaned: false })
            | Err(GitError::Timeout { .. })
            | Err(GitError::Failed { code: None, .. })
            | Err(GitError::Unknown(_)) => {
                return Err(GitError::Unknown(
                    "push was interrupted; remote outcome unknown".into(),
                ));
            }
            Err(e) => return Err(e),
        }
        // Its own time, but no cleanup (`cleaning`): setting the upstream undoes
        // and verifies nothing. A daemon that is stopping skips it.
        let cleanup = crate::commit::cleanup_ctx(ctx);
        if !self
            .branch(&cleanup, wt)
            .await
            .is_ok_and(|b| b.as_deref() == Some(&spec.branch))
            || !self
                .head(&cleanup, wt)
                .await
                .is_ok_and(|h| h.as_deref() == Some(&spec.commit))
        {
            return Ok(false);
        }
        let tracking = format!("refs/remotes/{}/{}", spec.remote, spec.branch);
        // The ref comes first: if it can't be written, nothing else changes.
        let install = async {
            self.refuse_symbolic(&cleanup, wt, &tracking).await?;
            let argv = ["rev-parse", "--verify", "--end-of-options", &tracking];
            let now = self.optional(&cleanup, wt, &argv).await?;
            // Newer git has moved it already, as part of the push.
            if now.as_ref() != Some(&spec.commit) {
                // An empty old value: the push saw no ref.
                let seen = spec.remote_tip.as_deref().unwrap_or_default();
                let argv = ["update-ref", "--no-deref", &tracking, &spec.commit, seen];
                self.text(&cleanup, wt, &argv).await?;
            }
            self.text(
                &cleanup,
                wt,
                &[
                    "config",
                    &format!("branch.{}.remote", spec.branch),
                    &spec.remote,
                ],
            )
            .await?;
            self.text(
                &cleanup,
                wt,
                &[
                    "config",
                    &format!("branch.{}.merge", spec.branch),
                    &spec.dest_ref,
                ],
            )
            .await?;
            Ok::<(), GitError>(())
        }
        .await;
        Ok(install.is_ok())
    }
}
