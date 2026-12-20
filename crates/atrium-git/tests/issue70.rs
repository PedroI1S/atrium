//! Issue #70: a ref is written or deleted under its own name, never through a
//! symbolic ref, and a ref that can't be read is never taken for a missing one.
mod support;
use atrium_git::{Git, GitError, Repo};
use atrium_protocol::git::{CommitRequest, MergeMode};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use support::Fixture;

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
        let result = f.git.delete_branch(&f.ctx, &repo, "mine", &dev, None).await;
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
        let other = branch(&f, target);
        let git = before(
            &f,
            "*'update-ref '*'-d refs/heads/mine '*",
            &format!("git symbolic-ref refs/heads/mine refs/heads/{target}"),
        );
        let result = git
            .delete_branch(&f.ctx, &repo, "mine", &tip(&f, "dev"), None)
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
        if pack {
            f.cmd(&["pack-refs", "--all"]);
        }
        let dev = (tip(&f, "dev"), branch(&f, "dev"));
        f.git
            .delete_branch(&f.ctx, &repo, "atrium/mine", &dev.0, Some("main"))
            .await
            .unwrap();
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
            .delete_branch(&f.ctx, &repo, "mine", &dev, None)
            .await
            .unwrap_err(),
        f.git
            .create_branch(&f.ctx, &repo, "mine", "dev")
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
        let git = f.program(&format!(
            "#!/bin/sh\nif [ -e hooks/deleted ]; then {}; fi\ncase \"$*\" in \
             *'update-ref '*'-d refs/heads/mine '*) git \"$@\" || exit; : > hooks/deleted; \
             {after}; exit 0 ;; esac\nexec git \"$@\"\n",
            if later.is_empty() { ":" } else { later }
        ));
        let result = git
            .delete_branch(&f.ctx, &repo, "mine", &tip(&f, "dev"), None)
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
            let result = f.git.create_branch(&f.ctx, &repo, "mine", at).await;
            assert_symbolic(result, "refs/heads/mine", target);
        }
        assert_eq!(stored(&f), was, "{target}");
    }
    let was = stored(&f);
    for at in ["dev", "main"] {
        assert!(matches!(
            f.git.create_branch(&f.ctx, &repo, "dev", at).await,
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
        let result = git.create_branch(&f.ctx, &repo, "mine", "main").await;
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
            .create_branch(&f.ctx, &repo, "ours", "main")
            .await
            .unwrap();
        let [[theirs, their_log], [ours, our_log]] = ["theirs", "ours"].map(|b| branch(&f, b));
        assert_eq!(ours, theirs);
        assert_eq!(our_log.is_some(), logs == "true");
        assert_eq!(without_time(our_log), without_time(their_log));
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
        let result = f.git.create_branch(&f.ctx, &repo, name, "main").await;
        assert!(
            matches!(result, Err(GitError::Invalid(_))),
            "{name:?}: {result:?}"
        );
    }
    // A branch and a folder of branches can't have one name.
    for name in ["folder", "dev/inside"] {
        let result = f.git.create_branch(&f.ctx, &repo, name, "main").await;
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
        .create_branch(&f.ctx, &repo, "own", "dev")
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
        .remove_worktree(&f.ctx, &repo, &path, false)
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
        // Git picks the remote by its URL.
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
    assert!(matches!(
        f.git.delete_branch(&f.ctx, &repo, "dev", &dev, None).await,
        Err(GitError::Precondition(_))
    ));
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
