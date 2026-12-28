//! Issue #70: a ref is written or deleted under its own name, never through a
//! symbolic ref, and a ref that can't be read is never taken for a missing one.
mod support;
use atrium_git::{BranchDelete, Git, GitError, Repo};
use atrium_host::{
    BoxFuture,
    supervise::{ProcessId, ProcessIdentity, ProcessOwner, ProcessRecorder},
};
use atrium_protocol::{
    git::{CommitRequest, DiffScope, GitOperation, MergeMode},
    limits::MAX_TEXT_BYTES,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use support::{Fixture, MARK, owned};

const NOWHERE: &str = "refs/heads/nowhere";

/// Every ref, reflog and setting as git stores it, so that nothing changes
/// unseen: a ref that dangles or is broken is in no listing of git's.
fn stored(f: &Fixture) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(path: &Path, into: &mut BTreeMap<PathBuf, Vec<u8>>) {
        if path.is_dir() {
            for entry in std::fs::read_dir(path).unwrap() {
                walk(&entry.unwrap().path(), into);
            }
        } else if path.exists() {
            into.insert(path.to_owned(), std::fs::read(path).unwrap());
        }
    }
    let mut files = BTreeMap::new();
    for name in ["HEAD", "config", "logs", "packed-refs", "refs", "worktrees"] {
        walk(&f.path().join(".git").join(name), &mut files);
    }
    files
}
/// A branch's own files: its tip and its reflog.
fn branch(f: &Fixture, name: &str) -> [Option<Vec<u8>>; 2] {
    ["refs", "logs/refs"]
        .map(|dir| std::fs::read(f.path().join(".git").join(dir).join("heads").join(name)).ok())
}
fn tip(f: &Fixture, name: &str) -> String {
    f.cmd(&["rev-parse", "--verify", name])
}
/// `dev` has the first commit, `main` one more.
fn fixture() -> Fixture {
    let f = Fixture::new();
    f.cmd(&["branch", "dev"]);
    f.cmd(&["commit", "--allow-empty", "-m", "second"]);
    f
}
async fn repo(f: &Fixture) -> Repo {
    f.git.discover(&f.ctx, f.path()).await.unwrap().repo
}
/// A git that first runs `script` when its arguments match `pattern`.
fn before(f: &Fixture, pattern: &str, script: &str) -> Git {
    f.program(&format!(
        "#!/bin/sh\ncase \"$*\" in {pattern}) : > '{}'; {script} ;; esac\nexec git \"$@\"\n",
        fired(f).display()
    ))
}
fn fired(f: &Fixture) -> PathBuf {
    f.path().join("hooks/fired")
}
fn break_ref(f: &Fixture, reference: &str) {
    let path = f.path().join(".git").join(reference);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "garbage\n").unwrap();
}
/// The refusal names the ref, where it points, and a way out.
fn assert_symbolic<T: std::fmt::Debug>(result: Result<T, GitError>, reference: &str, target: &str) {
    let Err(GitError::Precondition(message)) = result else {
        panic!("{reference}: {result:?}");
    };
    for part in [reference, target, "git symbolic-ref --delete"] {
        assert!(message.contains(part), "{part}: {message}");
    }
}

#[tokio::test]
async fn deleting_a_symbolic_branch_is_refused_and_changes_nothing() {
    let f = fixture();
    let repo = repo(&f).await;
    let dev = tip(&f, "dev");
    for target in ["refs/heads/dev", NOWHERE] {
        f.cmd(&["symbolic-ref", "refs/heads/mine", target]);
        let was = stored(&f);
        let result = f
            .git
            .delete_branch(&f.ctx, &repo, "mine", Some(&dev), false, MARK)
            .await;
        assert_symbolic(result, "refs/heads/mine", target);
        assert_eq!(stored(&f), was, "{target}");
    }
}

/// The link may go, as it has the name that was asked for. The branch it
/// points to may not.
#[tokio::test]
async fn a_branch_that_turns_symbolic_before_its_deletion_costs_no_other() {
    for target in ["dev", "main"] {
        let f = fixture();
        let repo = repo(&f).await;
        f.cmd(&["branch", "mine", "dev"]);
        f.mark("mine");
        let other = branch(&f, target);
        let git = before(
            &f,
            "*'update-ref '*'-d refs/heads/mine '*",
            &format!("git symbolic-ref refs/heads/mine refs/heads/{target}"),
        );
        let result = git
            .delete_branch(&f.ctx, &repo, "mine", Some(&tip(&f, "dev")), false, MARK)
            .await;
        assert!(fired(&f).exists());
        assert_eq!(branch(&f, target), other, "{target}");
        // `main` is at another commit than the expected one.
        assert_eq!(result.is_ok(), target == "dev", "{result:?}");
        assert_eq!(branch(&f, "mine")[0].is_none(), target == "dev");
    }
}

#[tokio::test]
async fn an_ordinary_branch_is_deleted_alone_loose_or_packed() {
    for pack in [false, true] {
        let f = fixture();
        let repo = repo(&f).await;
        f.cmd(&["branch", "atrium/mine", "dev"]);
        f.mark("atrium/mine");
        if pack {
            f.cmd(&["pack-refs", "--all"]);
        }
        let dev = (tip(&f, "dev"), branch(&f, "dev"));
        let deleted = f
            .git
            .delete_branch(&f.ctx, &repo, "atrium/mine", Some(&dev.0), true, MARK)
            .await
            .unwrap();
        assert_eq!(deleted, BranchDelete::Deleted);
        assert_eq!(branch(&f, "atrium/mine"), [None, None]);
        assert_eq!(f.cmd(&["branch", "--format=%(refname:short)"]), "dev\nmain");
        assert_eq!((tip(&f, "dev"), branch(&f, "dev")), dev);
    }
}

#[tokio::test]
async fn a_branch_that_cannot_be_read_is_an_error_everywhere() {
    let f = fixture();
    let repo = repo(&f).await;
    let dev = tip(&f, "dev");
    break_ref(&f, "refs/heads/mine");
    let was = stored(&f);
    let worktree = tempfile::tempdir().unwrap();
    let path = std::fs::canonicalize(worktree.path()).unwrap();
    for error in [
        f.git
            .delete_branch(&f.ctx, &repo, "mine", Some(&dev), false, MARK)
            .await
            .unwrap_err(),
        f.git
            .create_branch(&f.ctx, &repo, "mine", "dev", MARK)
            .await
            .unwrap_err(),
        f.git
            .add_worktree(&f.ctx, &repo, &path, "mine")
            .await
            .unwrap_err(),
    ] {
        let message = error.to_string();
        assert!(matches!(error, GitError::Precondition(_)), "{message}");
        for part in ["can't read refs/heads/mine", "git fsck"] {
            assert!(message.contains(part), "{message}");
        }
    }
    assert_eq!(stored(&f), was);
}

/// After git deleted the branch: the ref is there again, in a state that git
/// can't resolve, or git answers nothing more.
#[tokio::test]
async fn a_deletion_is_a_success_only_if_the_branch_is_proved_gone() {
    for (after, later) in [
        ("echo garbage > .git/refs/heads/mine", ""),
        ("git symbolic-ref refs/heads/mine refs/heads/nowhere", ""),
        ("git branch mine dev", ""),
        (":", "exit 1"),
        (":", "exit 128"),
        (":", "kill -KILL $$"),
    ] {
        let f = fixture();
        let repo = repo(&f).await;
        f.cmd(&["branch", "mine", "dev"]);
        f.mark("mine");
        let git = f.program(&format!(
            "#!/bin/sh\nif [ -e hooks/deleted ]; then {}; fi\ncase \"$*\" in \
             *'update-ref '*'-d refs/heads/mine '*) git \"$@\" || exit; : > hooks/deleted; \
             {after}; exit 0 ;; esac\nexec git \"$@\"\n",
            if later.is_empty() { ":" } else { later }
        ));
        let result = git
            .delete_branch(&f.ctx, &repo, "mine", Some(&tip(&f, "dev")), false, MARK)
            .await;
        assert!(f.path().join("hooks/deleted").exists());
        let Err(GitError::Unknown(message)) = result else {
            panic!("{after} {later}: {result:?}");
        };
        assert!(message.contains("refs/heads/mine"), "{message}");
    }
}

#[tokio::test]
async fn creating_over_any_existing_ref_is_refused_and_changes_nothing() {
    let f = fixture();
    let repo = repo(&f).await;
    for target in ["refs/heads/dev", NOWHERE] {
        f.cmd(&["symbolic-ref", "refs/heads/mine", target]);
        let was = stored(&f);
        for at in ["dev", "main"] {
            let result = f.git.create_branch(&f.ctx, &repo, "mine", at, MARK).await;
            assert_symbolic(result, "refs/heads/mine", target);
        }
        assert_eq!(stored(&f), was, "{target}");
    }
    let was = stored(&f);
    for at in ["dev", "main"] {
        assert!(matches!(
            f.git.create_branch(&f.ctx, &repo, "dev", at, MARK).await,
            Err(GitError::Precondition(_))
        ));
    }
    assert_eq!(stored(&f), was);
}

/// Somebody else makes the ref right before the write.
#[tokio::test]
async fn a_ref_made_during_the_creation_is_not_written_through() {
    for (made, dangles) in [
        ("git branch mine main", false),
        ("git branch mine dev", false),
        ("git symbolic-ref refs/heads/mine refs/heads/dev", false),
        ("git symbolic-ref refs/heads/mine refs/heads/nowhere", true),
    ] {
        let f = fixture();
        let repo = repo(&f).await;
        let dev = branch(&f, "dev");
        // The old command too, so that the old code meets the same ref.
        let pattern = "*'update-ref --no-deref -m '*' refs/heads/mine '*|*'branch -- mine '*";
        let git = before(&f, pattern, made);
        let result = git.create_branch(&f.ctx, &repo, "mine", "main", MARK).await;
        assert!(fired(&f).exists());
        assert_eq!(branch(&f, "dev"), dev, "{made}");
        assert_eq!(branch(&f, "nowhere"), [None, None], "{made}");
        // Git 2.39 replaces a dangling ref, and newer git refuses it.
        if dangles && result.is_ok() {
            assert_eq!(f.cmd(&["symbolic-ref", "HEAD"]), "refs/heads/main");
            assert_eq!(
                branch(&f, "mine")[0],
                Some(format!("{}\n", tip(&f, "main")).into_bytes())
            );
        } else {
            assert!(
                matches!(result, Err(GitError::Failed { .. })),
                "{made}: {result:?}"
            );
        }
    }
}

/// What `git branch` did for a new branch, and still holds.
#[tokio::test]
async fn a_new_branch_is_as_git_branch_makes_it() {
    let without_time = |log: Option<Vec<u8>>| {
        log.map(|log| {
            let log = String::from_utf8(log).unwrap();
            let (who, rest) = log.split_once("> ").unwrap();
            format!("{who}{}", rest.split_once('\t').unwrap().1)
        })
    };
    for logs in ["true", "false"] {
        let f = fixture();
        let repo = repo(&f).await;
        f.cmd(&["config", "core.logAllRefUpdates", logs]);
        f.cmd(&["config", "branch.autoSetupMerge", "always"]);
        let config = f.cmd(&["config", "--list"]);
        let head = tip(&f, "main");
        f.cmd(&["branch", "--", "theirs", &head]);
        f.git
            .create_branch(&f.ctx, &repo, "ours", "main", MARK)
            .await
            .unwrap();
        let [[theirs, their_log], [ours, our_log]] = ["theirs", "ours"].map(|b| branch(&f, b));
        assert_eq!(ours, theirs);
        assert_eq!(our_log.is_some(), logs == "true");
        assert_eq!(without_time(our_log), without_time(their_log));
        // Nothing but the mark (S7).
        let config = format!("{config}\nbranch.ours.atrium-id={MARK}");
        assert_eq!(f.cmd(&["config", "--list"]), config);
    }
}

#[tokio::test]
async fn names_that_git_branch_refuses_stay_refused() {
    let f = fixture();
    let repo = repo(&f).await;
    f.cmd(&["branch", "folder/inside"]);
    let was = stored(&f);
    for name in [
        "HEAD", "-x", "--force", "@{-1}", "a..b", "a.lock", "a b", "a*", "", "/a", "a/", ".a",
    ] {
        let refused = std::process::Command::new("git")
            .current_dir(f.path())
            .envs(f.base_env())
            .args(["check-ref-format", "--branch", name])
            .output()
            .unwrap();
        // `@{-1}` means a branch there, and is the name of none.
        assert!(!refused.status.success() || name == "@{-1}", "{name:?}");
        let result = f.git.create_branch(&f.ctx, &repo, name, "main", MARK).await;
        assert!(
            matches!(result, Err(GitError::Invalid(_))),
            "{name:?}: {result:?}"
        );
    }
    // A branch and a folder of branches can't have one name.
    for name in ["folder", "dev/inside"] {
        let result = f.git.create_branch(&f.ctx, &repo, name, "main", MARK).await;
        assert!(
            matches!(result, Err(GitError::Failed { .. })),
            "{name}: {result:?}"
        );
    }
    assert_eq!(stored(&f), was);
}

#[tokio::test]
async fn a_worktree_is_never_made_on_a_symbolic_branch() {
    let f = fixture();
    let repo = repo(&f).await;
    // Not in `/tmp`, which everybody can write to.
    let folder = tempfile::tempdir_in(f.path().parent().unwrap()).unwrap();
    let folder = folder.path();
    for target in ["refs/heads/dev", NOWHERE] {
        f.cmd(&["symbolic-ref", "refs/heads/mine", target]);
        let was = stored(&f);
        let path = folder.join("refused");
        f.git.create_leaf(&repo, &path).unwrap();
        let result = f.git.add_worktree(&f.ctx, &repo, &path, "mine").await;
        assert_symbolic(result, "refs/heads/mine", target);
        assert_eq!(stored(&f), was, "{target}");
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
        std::fs::remove_dir(&path).unwrap();
    }

    let dev = branch(&f, "dev");
    f.git
        .create_branch(&f.ctx, &repo, "own", "dev", MARK)
        .await
        .unwrap();
    let path = folder.join("own");
    f.git.create_leaf(&repo, &path).unwrap();
    let entry = f.git.add_worktree(&f.ctx, &repo, &path, "own").await;
    assert_eq!(entry.unwrap().branch.as_deref(), Some("own"));
    f.at(&path, &["commit", "--allow-empty", "-m", "in own"]);
    assert_eq!(branch(&f, "dev"), dev);
    let own = branch(&f, "own");
    f.git
        .remove_worktree(&f.ctx, &repo, &path, owned(&f.git, &repo, &path), false)
        .await
        .unwrap();
    assert_eq!([branch(&f, "own"), branch(&f, "dev")], [own, dev]);
}

/// A bare repository as `origin`. It is removed with the folder.
fn origin(f: &Fixture) -> tempfile::TempDir {
    let remote = tempfile::tempdir().unwrap();
    f.at(remote.path(), &["init", "--bare"]);
    let url = format!("file://{}", remote.path().display());
    f.cmd(&["remote", "add", "origin", &url]);
    remote
}

/// Newer git itself writes the ref that a fetch refspec names, as part of the
/// push. So the preview refuses a symbolic one, and the push looks again.
#[tokio::test]
async fn a_push_that_would_write_through_a_symbolic_ref_is_refused() {
    const CUSTOM: &str = "+refs/heads/*:refs/copies/*/here";
    const USUAL: &str = "refs/remotes/origin/main";
    const COPY: &str = "refs/copies/main/here";
    for (refspec, other_remote, reference, target) in [
        (None, false, USUAL, "refs/heads/dev"),
        (None, false, USUAL, NOWHERE),
        // Atrium writes it, whatever the refspecs say.
        (Some(CUSTOM), false, USUAL, "refs/heads/dev"),
        (Some(CUSTOM), false, COPY, "refs/heads/dev"),
        (
            Some("refs/heads/main:refs/copies/main/here"),
            false,
            COPY,
            NOWHERE,
        ),
        // Git 2.56 writes no tracking ref if two remotes have the URL. Atrium
        // doesn't count on that, and looks at the refs of both.
        (Some(CUSTOM), true, COPY, "refs/heads/dev"),
    ] {
        let case = format!("{refspec:?} {other_remote} {reference} {target}");
        let f = fixture();
        let remote = origin(&f);
        // `dev` gets a commit that nothing else holds.
        f.cmd(&["checkout", "dev"]);
        f.cmd(&["commit", "--allow-empty", "-m", "only in dev"]);
        f.cmd(&["checkout", "main"]);
        if let Some(refspec) = refspec {
            let mut key = "remote.origin.fetch";
            if other_remote {
                let url = f.cmd(&["config", "remote.origin.url"]);
                f.cmd(&["remote", "add", "other", &url]);
                key = "remote.other.fetch";
            }
            f.cmd(&["config", key, refspec]);
        }
        let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
        f.cmd(&["symbolic-ref", reference, target]);
        let was = stored(&f);
        assert_symbolic(
            f.git.push_spec(&f.ctx, f.path(), None).await,
            reference,
            target,
        );
        assert_symbolic(f.git.push(&f.ctx, f.path(), &spec).await, reference, target);
        assert_eq!(stored(&f), was, "{case}");
        assert_eq!(f.at(remote.path(), &["for-each-ref"]), "", "{case}");
    }
}

/// Symbolic refs that no push to this URL writes, and one that git can't read,
/// which isn't written through either way.
#[tokio::test]
async fn only_the_refs_that_a_push_writes_are_looked_at() {
    let f = fixture();
    let _remote = origin(&f);
    f.cmd(&["remote", "add", "other", "file:///elsewhere"]);
    for reference in ["refs/remotes/other/main", "refs/remotes/origin/dev"] {
        f.cmd(&["symbolic-ref", reference, "refs/heads/dev"]);
    }
    let dev = branch(&f, "dev");
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    assert!(f.git.push(&f.ctx, f.path(), &spec).await.unwrap());
    assert_eq!(branch(&f, "dev"), dev);

    break_ref(&f, "refs/remotes/origin/main");
    let Err(GitError::Precondition(message)) = f.git.push_spec(&f.ctx, f.path(), None).await else {
        panic!("an unreadable tracking ref");
    };
    assert!(message.contains("can't read refs/remotes/origin/main"));
}

/// Between the push and the write of its tracking ref, that ref turns symbolic
/// or moves. `seen`: the push saw one, at `dev`'s commit. Without a fetch
/// refspec, git leaves the ref to Atrium in every version.
#[tokio::test]
async fn a_tracking_ref_that_changes_during_a_push_costs_nothing() {
    const TRACKING: &str = "refs/remotes/origin/main";
    for (change, seen, replaced) in [
        ("symbolic-ref REF refs/heads/dev", true, true),
        ("symbolic-ref REF refs/heads/other", true, false),
        ("symbolic-ref REF refs/heads/dev", false, false),
        ("update-ref REF refs/heads/other", true, false),
        ("update-ref REF refs/heads/other", false, false),
    ] {
        let f = fixture();
        let remote = origin(&f);
        let third = f.cmd(&["commit-tree", "HEAD^{tree}", "-p", "dev", "-m", "third"]);
        f.cmd(&["branch", "other", &third]);
        if seen {
            f.cmd(&["push", "origin", "dev:main"]);
            assert_eq!(tip(&f, TRACKING), tip(&f, "dev"));
        }
        f.cmd(&["config", "--unset-all", "remote.origin.fetch"]);
        let branches = ["main", "dev", "other"];
        let was = branches.map(|b| branch(&f, b));
        let config = f.cmd(&["config", "--list"]);
        let git = before(
            &f,
            &format!("*'update-ref '*'{TRACKING} '*"),
            &format!("git {}", change.replace("REF", TRACKING)),
        );
        let spec = git.push_spec(&f.ctx, f.path(), None).await.unwrap();
        assert_eq!(spec.remote_tip.is_some(), seen);
        let upstream_set = git.push(&f.ctx, f.path(), &spec).await.unwrap();
        assert!(fired(&f).exists());
        let case = format!("{change}, {seen}");
        assert_eq!(upstream_set, replaced, "{case}");
        assert_eq!(branches.map(|b| branch(&f, b)), was, "{case}");
        assert_eq!(
            f.at(remote.path(), &["rev-parse", "refs/heads/main"]),
            spec.commit
        );
        if replaced {
            assert_eq!(tip(&f, TRACKING), spec.commit);
        } else {
            assert_ne!(tip(&f, TRACKING), spec.commit, "{case}");
            assert_eq!(f.cmd(&["config", "--list"]), config, "{case}");
        }
    }
}

/// The remote's `HEAD`, which is symbolic by design, stays too.
#[tokio::test]
async fn an_ordinary_push_moves_only_its_tracking_ref() {
    let f = fixture();
    let _remote = origin(&f);
    f.cmd(&["push", "origin", "dev:main", "dev:dev"]);
    let head = "refs/remotes/origin/HEAD";
    f.cmd(&["symbolic-ref", head, "refs/remotes/origin/main"]);
    let was = stored(&f);
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    assert!(f.git.push(&f.ctx, f.path(), &spec).await.unwrap());
    let now = stored(&f);
    let changed: Vec<_> = now
        .iter()
        .filter(|(path, bytes)| was.get(*path) != Some(*bytes))
        .map(|(path, _)| path.strip_prefix(f.path().join(".git")).unwrap())
        .collect();
    assert_eq!(
        changed,
        [
            "config",
            "logs/refs/remotes/origin/main",
            "refs/remotes/origin/main"
        ]
        .map(Path::new)
    );
    assert_eq!(now.len(), was.len());
    assert_eq!(tip(&f, "refs/remotes/origin/main"), spec.commit);
}

/// What guards a push is asked from the config: no answer isn't "not set".
#[tokio::test]
async fn a_push_is_not_prepared_if_the_config_cannot_be_read() {
    let f = fixture();
    let _remote = origin(&f);
    f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    for question in [
        "--get branch.main.remote",
        "--get remote.origin.mirror",
        "--name-only --get-regexp ^remote",
        "--get-regexp ^url",
        "--null --get-regexp ^remote",
    ] {
        for end in ["exit 128", "kill -KILL $$"] {
            let _ = std::fs::remove_file(fired(&f));
            let git = before(&f, &format!("*'{question}'*"), end);
            let result = git.push_spec(&f.ctx, f.path(), None).await;
            assert!(fired(&f).exists(), "{question}");
            assert!(
                matches!(result, Err(GitError::Failed { .. })),
                "{question}, {end}: {result:?}"
            );
        }
    }
}

/// Records no process once the file is there.
struct Failing(PathBuf);
impl ProcessRecorder for Failing {
    fn intent(&self, _: &ProcessOwner) -> BoxFuture<'_, Result<ProcessId, String>> {
        Box::pin(async {
            if self.0.exists() {
                return Err("disk full".into());
            }
            Ok(ProcessId(1))
        })
    }
    fn start(&self, _: ProcessId, _: bool, spawn: &mut dyn FnMut()) -> bool {
        spawn();
        true
    }
    fn confirm(&self, _: ProcessId, _: &ProcessIdentity) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn clear(&self, _: ProcessId) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
    fn unverified(&self, _: ProcessId, _: &str) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}
/// No command after the one that matches `pattern` can be recorded.
fn unrecorded_after(f: &Fixture, pattern: &str) -> Git {
    before(f, pattern, ":");
    Git::new(
        Some(f.path().join("hooks/git-wrapper")),
        f.base_env(),
        f.path().join("hooks/empty"),
        Arc::new(Failing(fired(f))),
    )
}
fn append_config(f: &Fixture, text: &[u8]) {
    let path = f.path().join(".git/config");
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(text).unwrap();
}

const OTHER_URL: &str = "*'get-url --push --all -- other'*";
const OTHER_REF: &str = "*'symbolic-ref '*'refs/remotes/other/main'*";

/// Another remote with this push URL matters, and a question about it that has
/// no answer is an error.
#[tokio::test]
async fn an_error_about_another_remote_stops_the_push() {
    const URL: &str = OTHER_URL;
    const REF: &str = OTHER_REF;
    let f = fixture();
    let _remote = origin(&f);
    let url = f.cmd(&["config", "remote.origin.url"]);
    f.cmd(&["remote", "add", "other", &url]);
    for (question, end) in [
        (URL, "kill -KILL $$"),
        (URL, "exit 2"),
        (REF, "kill -KILL $$"),
    ] {
        let _ = std::fs::remove_file(fired(&f));
        let git = before(&f, question, end);
        let result = git.push_spec(&f.ctx, f.path(), None).await;
        assert!(fired(&f).exists(), "{question}");
        assert!(
            matches!(result, Err(GitError::Failed { .. })),
            "{question}, {end}: {result:?}"
        );
    }
    std::fs::remove_file(fired(&f)).unwrap();
    let git = unrecorded_after(&f, URL);
    let result = git.push_spec(&f.ctx, f.path(), None).await;
    assert!(matches!(result, Err(GitError::Record(_))), "{result:?}");
}

/// So no question about them can fail, either.
#[tokio::test]
async fn the_refs_of_a_remote_with_another_url_are_never_asked_about() {
    let f = fixture();
    let _remote = origin(&f);
    f.cmd(&["remote", "add", "other", "file:///elsewhere"]);
    break_ref(&f, "refs/remotes/other/main");
    let git = before(&f, OTHER_REF, "kill -KILL $$");
    git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    assert!(!fired(&f).exists());
}

/// URLs are compared as bytes.
#[tokio::test]
async fn another_remote_whose_url_is_not_utf8_does_not_stop_a_push() {
    let f = fixture();
    let _remote = origin(&f);
    append_config(
        &f,
        b"[remote \"other\"]\n\turl = file:///\xff\n\tfetch = +refs/heads/*:refs/remotes/other/*\n",
    );
    f.cmd(&["symbolic-ref", "refs/remotes/other/main", "refs/heads/dev"]);
    f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
}

/// So are names, refspecs and `insteadOf`.
#[tokio::test]
async fn other_settings_that_are_not_utf8_do_not_stop_a_push() {
    for text in [
        &b"[remote \"caf\xe9\"]\n\turl = file:///x\n"[..],
        b"[remote \"other\"]\n\turl = file:///x\n\tfetch = +refs/heads/*:refs/\xff/*\n",
        b"[url \"y:\"]\n\tinsteadOf = \xff\n",
    ] {
        let f = fixture();
        let _remote = origin(&f);
        append_config(&f, text);
        let result = f.git.push_spec(&f.ctx, f.path(), None).await;
        assert!(
            result.is_ok(),
            "{}: {result:?}",
            String::from_utf8_lossy(text)
        );
    }
}

/// Git ignores these two names, also where the URL is the same.
#[tokio::test]
async fn settings_of_what_is_no_remote_do_not_stop_a_push() {
    let mut refused = vec![];
    for name in ["/abs", ""] {
        let f = fixture();
        let _remote = origin(&f);
        let url = f.cmd(&["config", "remote.origin.url"]);
        let fetch = "+refs/heads/*:refs/remotes/x/*";
        let text = format!("[remote \"{name}\"]\n\turl = {url}\n\tfetch = {fetch}\n");
        append_config(&f, text.as_bytes());
        f.cmd(&["symbolic-ref", "refs/remotes/x/main", "refs/heads/dev"]);
        let dev = tip(&f, "dev");
        match f.git.push_spec(&f.ctx, f.path(), None).await {
            Ok(spec) => assert!(f.git.push(&f.ctx, f.path(), &spec).await.unwrap()),
            Err(error) => refused.push((name, error)),
        }
        assert_eq!(tip(&f, "dev"), dev, "{name}");
    }
    assert!(refused.is_empty(), "{refused:?}");
}

/// Git reads `remote..fetch` as a setting of a remote named `.fetch`.
#[tokio::test]
async fn a_fetch_refspec_without_a_remote_name_is_that_of_another_remote() {
    let f = fixture();
    let remote = origin(&f);
    let url = format!("file://{}", remote.path().display());
    // `origin` has the same push URL, but git finds only `.fetch` by it.
    f.cmd(&["config", "--unset", "remote.origin.url"]);
    let text = format!(
        "[url \"{url}\"]\n\tinsteadOf = origin\n[remote \".fetch\"]\n\turl = {url}\n\
         [remote \"\"]\n\tfetch = +refs/heads/*:refs/remotes/x/*\n"
    );
    append_config(&f, text.as_bytes());
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    assert_eq!((&*spec.remote, &*spec.url), ("origin", &*url));
    f.cmd(&["symbolic-ref", "refs/remotes/x/main", "refs/heads/dev"]);
    let dev = branch(&f, "dev");
    for result in [
        f.git.push_spec(&f.ctx, f.path(), None).await.map(drop),
        f.git.push(&f.ctx, f.path(), &spec).await.map(drop),
    ] {
        assert!(
            matches!(&result, Err(GitError::Precondition(m)) if m.contains("refs/remotes/x/main")),
            "{result:?}"
        );
    }
    assert_eq!(branch(&f, "dev"), dev);
}

/// Git prints one URL per line, also one that has a line break itself.
#[tokio::test]
async fn a_line_of_another_url_is_not_the_push_url() {
    let f = fixture();
    let _remote = origin(&f);
    let url = f.cmd(&["config", "remote.origin.url"]);
    f.cmd(&["remote", "add", "other", &format!("{url}\nmore")]);
    f.cmd(&["symbolic-ref", "refs/remotes/other/main", "refs/heads/dev"]);
    f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    let add = |url: &str| {
        f.cmd(&["config", "--add", "remote.other.url", url]);
    };
    add("file:///elsewhere");
    f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    // It is found as the last URL, and as the first.
    for last in [true, false] {
        if last {
            add(&url);
        } else {
            f.cmd(&["config", "--replace-all", "remote.other.url", &url]);
            add("file:///elsewhere");
        }
        let result = f.git.push_spec(&f.ctx, f.path(), None).await;
        assert!(
            matches!(&result, Err(GitError::Precondition(m)) if m.contains("remotes/other/main")),
            "{last}: {result:?}"
        );
    }
}

/// S4: so `.url` can be a remote too, and a push to it would go to that
/// remote's URL instead of the one shown.
#[tokio::test]
async fn a_url_that_is_the_name_of_a_remote_without_a_section_is_refused() {
    let mut accepted = vec![];
    for (name, text) in [
        (".url", "url = file:///elsewhere"),
        (".pushurl", "pushurl = file:///elsewhere"),
        (".fetch", "fetch = +refs/heads/*:refs/remotes/x/*"),
    ] {
        let f = fixture();
        let _remote = origin(&f);
        f.cmd(&["config", "remote.origin.url", name]);
        f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
        append_config(&f, format!("[remote \"\"]\n\t{text}\n").as_bytes());
        match f.git.push_spec(&f.ctx, f.path(), None).await {
            Err(GitError::Precondition(m)) if m.contains("names a configured remote") => {}
            result => accepted.push((name, result.map(|spec| spec.url))),
        }
    }
    assert!(accepted.is_empty(), "{accepted:?}");
}

#[tokio::test]
async fn a_symbolic_ref_whose_name_is_not_utf8_is_refused_by_name() {
    let f = fixture();
    let _remote = origin(&f);
    if !support::supports_non_utf8_filenames(f.path()) {
        return;
    }
    append_config(
        &f,
        b"[remote \"origin\"]\n\tfetch = +refs/heads/*:refs/\xff/*\n",
    );
    let linked = std::process::Command::new("git")
        .current_dir(f.path())
        .envs(f.base_env())
        .arg("symbolic-ref")
        .arg(OsStr::from_bytes(b"refs/\xff/main"))
        .arg("refs/heads/dev")
        .status()
        .unwrap();
    assert!(linked.success());
    assert_symbolic(
        f.git.push_spec(&f.ctx, f.path(), None).await,
        "refs/\u{fffd}/main",
        "refs/heads/dev",
    );
}

#[tokio::test]
async fn a_refspec_may_name_a_ref_that_looks_like_an_option() {
    let f = fixture();
    let _remote = origin(&f);
    f.cmd(&["config", "remote.origin.fetch", "refs/heads/main:-foo"]);
    let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
    f.write(".git/-foo", "ref: refs/heads/dev\n");
    let dev = branch(&f, "dev");
    assert_symbolic(
        f.git.push(&f.ctx, f.path(), &spec).await,
        "-foo",
        "refs/heads/dev",
    );
    assert_eq!(branch(&f, "dev"), dev);
}

/// S14: a message is at most `MAX_TEXT_BYTES` as JSON. It is cut where git or
/// the repository speaks, not where it says what to do.
fn fits(message: &str) {
    let size = serde_json::to_vec(message).unwrap().len();
    assert!(size <= MAX_TEXT_BYTES, "{size}");
}

#[tokio::test]
async fn a_long_symbolic_target_does_not_push_out_the_advice() {
    let f = fixture();
    let repo = repo(&f).await;
    // A quote takes two bytes as JSON. macOS takes no path over 1024 bytes, so
    // there git can't follow a target that would fill the message alone.
    let parts = if cfg!(target_os = "macos") { 3 } else { 11 };
    let target = format!("refs/heads/{}", vec!["\"".repeat(210); parts].join("/"));
    f.cmd(&["symbolic-ref", "refs/heads/mine", &target]);
    let dev = tip(&f, "dev");
    let result = f
        .git
        .delete_branch(&f.ctx, &repo, "mine", Some(&dev), false, MARK)
        .await;
    let Err(GitError::Precondition(message)) = result else {
        panic!("{result:?}");
    };
    fits(&message);
    assert!(message.starts_with("refs/heads/mine is a symbolic ref to refs/heads/\"\""));
    assert!(message.contains('…'), "{message}");
    assert!(message.ends_with("`git symbolic-ref --delete`, or use another branch"));
}

/// Deletes `mine` while git has much to say before it fails.
async fn noisy_deletion(pattern: &str) -> GitError {
    let f = fixture();
    let repo = repo(&f).await;
    f.cmd(&["branch", "mine", "dev"]);
    f.mark("mine");
    let noise = f.path().join("hooks/noise");
    let text = format!("{}\nfatal: the reason\n", "\"\\\t".repeat(7000));
    std::fs::write(&noise, text).unwrap();
    let fail = format!("cat '{}' >&2; exit 128", noise.display());
    before(&f, pattern, &fail)
        .delete_branch(&f.ctx, &repo, "mine", Some(&tip(&f, "dev")), false, MARK)
        .await
        .unwrap_err()
}

#[tokio::test]
async fn a_noisy_git_does_not_push_out_the_advice_of_a_refusal() {
    let error = noisy_deletion("*'symbolic-ref '*").await;
    let GitError::Precondition(message) = error else {
        panic!("{error:?}");
    };
    fits(&message);
    for part in ["can't read refs/heads/mine", "`git fsck`", "…"] {
        assert!(message.contains(part), "{part}: {message}");
    }
    assert!(message.ends_with("fatal: the reason"), "{message}");
}

#[tokio::test]
async fn a_noisy_git_does_not_push_out_the_advice_after_a_deletion() {
    let error = noisy_deletion("*'update-ref --stdin'*").await;
    let GitError::Unknown(message) = error else {
        panic!("{error:?}");
    };
    fits(&message);
    for part in ["git deleted refs/heads/mine", "`git show-ref`", "…"] {
        assert!(message.contains(part), "{part}: {message}");
    }
    assert!(message.ends_with("fatal: the reason"), "{message}");
}

/// Git takes `HEAD` for the checkout's commit, also if a branch has that name.
#[tokio::test]
async fn head_is_the_name_of_no_branch() {
    let f = fixture();
    let repo = repo(&f).await;
    let dev = tip(&f, "dev");
    f.cmd(&["update-ref", "refs/heads/HEAD", &dev]);
    let folder = tempfile::tempdir_in(f.path().parent().unwrap()).unwrap();
    let path = folder.path().join("leaf");
    f.git.create_leaf(&repo, &path).unwrap();
    let was = stored(&f);
    for result in [
        f.git
            .create_branch(&f.ctx, &repo, "HEAD", "dev", MARK)
            .await,
        f.git
            .delete_branch(&f.ctx, &repo, "HEAD", Some(&dev), false, MARK)
            .await
            .map(|_| ()),
        f.git
            .add_worktree(&f.ctx, &repo, &path, "HEAD")
            .await
            .map(|_| ()),
        f.git
            .merge_spec(&f.ctx, f.path(), "HEAD", "main", MergeMode::NoFf)
            .await
            .map(|_| ()),
    ] {
        assert!(matches!(result, Err(GitError::Invalid(_))), "{result:?}");
    }
    assert_eq!(stored(&f), was);
    assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
}

/// An unborn `HEAD` takes three questions. An error of the second one isn't
/// hidden by the answer to the first.
#[tokio::test]
async fn an_unborn_head_does_not_hide_a_later_error() {
    let f = fixture();
    f.cmd(&["checkout", "--orphan", "unborn"]);
    let info = f.git.commit_info(&f.ctx, f.path()).await.unwrap();
    assert_eq!(info.head, None);
    let git = unrecorded_after(&f, "*'rev-parse --verify HEAD'*");
    let result = git.commit_info(&f.ctx, f.path()).await;
    assert!(matches!(result, Err(GitError::Record(_))), "{result:?}");
}

/// Git puts the base of an empty `insteadOf` before every URL, so the previewed
/// one is never what it would push to.
#[tokio::test]
async fn an_empty_instead_of_rewrites_every_url_and_is_refused() {
    for key in ["insteadOf", "pushInsteadOf"] {
        let f = fixture();
        let _remote = origin(&f);
        let url = f.cmd(&["config", "remote.origin.url"]);
        f.cmd(&["config", &format!("url.x:.{key}"), ""]);
        let get = ["remote", "get-url", "--push", "origin"];
        assert_eq!(f.cmd(&get), format!("x:{url}"));
        let result = f.git.push_spec(&f.ctx, f.path(), None).await;
        let Err(GitError::Precondition(message)) = result else {
            panic!("{key}: {result:?}");
        };
        assert!(message.contains("not a fixed point"), "{message}");
    }
}

/// Only exit 1 of `git config` means that nothing is set.
#[tokio::test]
async fn required_filters_that_cannot_be_read_are_not_taken_for_none() {
    for end in ["exit 128", "kill -KILL $$"] {
        let f = fixture();
        f.write("initial", "changed\n");
        let git = before(&f, "*'.required$'*", end);
        let request = f.request(&["initial"], "changed");
        let result = git.commit(&f.ctx, f.path(), &request).await;
        assert!(fired(&f).exists());
        assert!(matches!(result, Err(GitError::Failed { .. })), "{result:?}");
        assert_eq!(Some(tip(&f, "main")), request.expected_head);
    }
}

#[tokio::test]
async fn a_partial_clone_that_cannot_be_told_is_an_error() {
    for end in ["exit 128", "kill -KILL $$"] {
        let f = fixture();
        f.write("initial", "changed\n");
        let git = before(&f, "*'.promisor$'*", end);
        let result = git
            .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
            .await;
        assert!(fired(&f).exists());
        assert!(matches!(result, Err(GitError::Failed { .. })), "{result:?}");
    }
}

#[tokio::test]
async fn a_main_checkout_whose_setting_cannot_be_read_is_an_error() {
    let f = fixture();
    let separate = tempfile::tempdir().unwrap();
    let [main, folder] = ["main", "folder"].map(|name| separate.path().join(name));
    f.cmd(&[
        "init",
        "--separate-git-dir",
        folder.to_str().unwrap(),
        main.to_str().unwrap(),
    ]);
    f.git.discover(&f.ctx, &main).await.unwrap();
    let git = before(&f, "*'--get core.worktree'*", "exit 128");
    let result = git.discover(&f.ctx, &main).await;
    assert!(fired(&f).exists());
    assert!(matches!(result, Err(GitError::Failed { .. })), "{result:?}");
}
#[tokio::test]
async fn a_state_file_that_cannot_be_followed_is_not_taken_for_none() {
    let f = fixture();
    let before = f.git.status(&f.ctx, f.path(), None).await.unwrap();
    assert_eq!(before.operation, None);
    // It is there, though nothing can be read through it.
    let state = f.path().join(".git/rebase-merge");
    std::os::unix::fs::symlink("rebase-merge", &state).unwrap();
    let now = f.git.status(&f.ctx, f.path(), None).await.unwrap();
    assert_eq!(now.operation, Some(GitOperation::Rebase));
    let merge = f
        .git
        .merge_spec(&f.ctx, f.path(), "dev", "main", MergeMode::NoFf)
        .await
        .unwrap();
    let blocker = "an operation is in progress";
    assert!(merge.blockers.iter().any(|b| b == blocker));
}

/// `HEAD` may go through a symbolic branch. Git names the branch at its end,
/// and so does Atrium: what is shown, protected and moved is that one.
#[tokio::test]
async fn a_checkout_through_a_symbolic_branch_goes_by_the_real_one() {
    let f = fixture();
    let repo = repo(&f).await;
    f.cmd(&["symbolic-ref", "refs/heads/mine", "refs/heads/dev"]);
    f.cmd(&["checkout", "mine"]);
    let info = f.git.commit_info(&f.ctx, f.path()).await.unwrap();
    assert_eq!(info.branch.as_deref(), Some("dev"));
    let dev = tip(&f, "dev");
    f.mark("dev");
    let deleted = f
        .git
        .delete_branch(&f.ctx, &repo, "dev", Some(&dev), false, MARK)
        .await;
    assert!(
        matches!(&deleted, Err(GitError::Precondition(why)) if why.contains("checked out")),
        "{deleted:?}"
    );
    for (into, blocked) in [("mine", true), ("dev", false)] {
        let spec = f
            .git
            .merge_spec(&f.ctx, f.path(), "main", into, MergeMode::FfOnly)
            .await
            .unwrap();
        assert_eq!(!spec.blockers.is_empty(), blocked, "{into}");
    }
    let main = branch(&f, "main");
    f.write("initial", "changed\n");
    let request: CommitRequest = f.request(&["initial"], "in dev");
    let commit = f.git.commit(&f.ctx, f.path(), &request).await.unwrap();
    assert_eq!(tip(&f, "dev"), commit);
    assert_eq!(branch(&f, "main"), main);
    assert_eq!(
        f.cmd(&["symbolic-ref", "refs/heads/mine"]),
        "refs/heads/dev"
    );
}
