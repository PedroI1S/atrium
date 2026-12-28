//! Issue #67: no ref name over its cap is given out (S14), and nothing stays
//! in the temp folder. The process record after a cancel is in `runner.rs`.
mod support;
use atrium_git::{BranchDelete, GitError, PushSpec};
use atrium_protocol::{
    git::{MergeMode, UpstreamStatus},
    limits::MAX_REF_BYTES,
};
use std::path::{Path, PathBuf};
use support::{Fixture, MARK, owned};

/// One byte and three bytes a character: a cap in characters would let the
/// second one through.
const UNITS: [&str; 2] = ["x", "漢"];

/// A branch name of exactly so many bytes, in two parts: a file name can't
/// hold it all.
fn name(bytes: usize, unit: &str) -> String {
    let part = |bytes: usize| {
        let rest = "x".repeat(bytes % unit.len());
        unit.repeat(bytes / unit.len()) + &rest
    };
    let first = bytes / 2;
    let name = format!("{}/{}", part(first), part(bytes - first - 1));
    assert_eq!(name.len(), bytes);
    name
}

#[tokio::test]
async fn commit_info_leaves_out_a_branch_over_the_cap() {
    let f = Fixture::new();
    for unit in UNITS {
        for bytes in [MAX_REF_BYTES, MAX_REF_BYTES + 1] {
            let branch = name(bytes, unit);
            f.cmd(&["checkout", "-qb", &branch]);
            let info = f.git.commit_info(&f.ctx, f.path()).await.unwrap();
            assert_eq!(info.branch, (bytes == MAX_REF_BYTES).then_some(branch));
            assert_eq!(info.head, Some(f.cmd(&["rev-parse", "HEAD"])));
        }
    }
}

#[tokio::test]
async fn status_leaves_out_an_upstream_over_the_cap() {
    let f = Fixture::new();
    f.cmd(&["remote", "add", "origin", "file:///unused"]);
    f.cmd(&["config", "branch.main.remote", "origin"]);
    f.cmd(&["commit", "--allow-empty", "-m", "second"]);
    for unit in UNITS {
        for bytes in [MAX_REF_BYTES, MAX_REF_BYTES + 1] {
            let branch = name(bytes - "origin/".len(), unit);
            let upstream = format!("origin/{branch}");
            let tracking = format!("refs/remotes/{upstream}");
            f.cmd(&["update-ref", &tracking, "HEAD~"]);
            let merge = format!("refs/heads/{branch}");
            f.cmd(&["config", "branch.main.merge", &merge]);
            let argv = ["rev-parse", "--abbrev-ref", "main@{upstream}"];
            assert_eq!(f.cmd(&argv), upstream, "git has the upstream");

            let status = f.git.status(&f.ctx, f.path(), None).await.unwrap();
            let expected = UpstreamStatus {
                name: upstream,
                ahead: 1,
                behind: 0,
            };
            assert_eq!(
                status.upstream,
                (bytes == MAX_REF_BYTES).then_some(expected)
            );
        }
    }
}

#[tokio::test]
async fn a_push_to_a_ref_over_the_cap_is_refused() {
    let f = Fixture::new();
    let remote = tempfile::tempdir().unwrap();
    f.at(remote.path(), &["init", "--bare"]);
    let url = format!("file://{}", remote.path().display());
    f.cmd(&["remote", "add", "origin", &url]);
    let refs = || f.at(remote.path(), &["for-each-ref", "--format=%(refname)"]);
    for unit in UNITS {
        // `refs/heads/` counts.
        let longest = MAX_REF_BYTES - "refs/heads/".len();
        let branch = name(longest, unit);
        f.cmd(&["checkout", "-qb", &branch]);
        let spec = f.git.push_spec(&f.ctx, f.path(), None).await.unwrap();
        assert_eq!(spec.dest_ref, format!("refs/heads/{branch}"));
        assert_eq!(spec.dest_ref.len(), MAX_REF_BYTES);
        assert!(f.git.push(&f.ctx, f.path(), &spec).await.unwrap());
        let pushed = refs();
        assert!(pushed.lines().any(|name| name == spec.dest_ref));

        let branch = name(longest + 1, unit);
        f.cmd(&["checkout", "-qb", &branch]);
        let preview = f.git.push_spec(&f.ctx, f.path(), None).await;
        assert!(matches!(preview, Err(GitError::Invalid(_))), "{preview:?}");
        let spec = PushSpec {
            dest_ref: format!("refs/heads/{branch}"),
            branch,
            remote_tip: None,
            commits: None,
            ..spec
        };
        let result = f.git.push(&f.ctx, f.path(), &spec).await;
        assert!(matches!(result, Err(GitError::Invalid(_))), "{result:?}");
        assert_eq!(refs(), pushed);
    }
}

/// Outside a push, the cap is the branch name's own: `refs/heads/` in front of
/// it doesn't count.
#[tokio::test]
async fn a_branch_up_to_the_cap_can_be_made_used_merged_and_deleted() {
    let f = Fixture::new();
    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    // Not in `/tmp`, which everybody can write to.
    let folder = tempfile::tempdir_in(f.path().parent().unwrap()).unwrap();
    let path = folder.path().join("leaf");
    let with_prefix = MAX_REF_BYTES - "refs/heads/".len();
    for unit in UNITS {
        for bytes in [with_prefix, with_prefix + 1, MAX_REF_BYTES] {
            let branch = name(bytes, unit);
            let made = f
                .git
                .create_branch(&f.ctx, &repo, &branch, "main", MARK)
                .await;
            assert!(made.is_ok(), "{bytes}: {made:?}");

            f.git.create_leaf(&repo, &path).unwrap();
            let entry = f.git.add_worktree(&f.ctx, &repo, &path, &branch).await;
            assert_eq!(entry.unwrap().branch.as_ref(), Some(&branch));
            f.at(&path, &["commit", "--allow-empty", "-m", "in the branch"]);
            let tip = f.at(&path, &["rev-parse", "HEAD"]);
            let tree = owned(&f.git, &repo, &path);
            let removed = f
                .git
                .remove_worktree(&f.ctx, &repo, &path, tree, false)
                .await;
            removed.unwrap();

            let spec = f
                .git
                .merge_spec(&f.ctx, f.path(), &branch, "main", MergeMode::FfOnly)
                .await
                .unwrap();
            assert_eq!(spec.branch_commit, tip);
            let merged = f.git.merge(&f.ctx, f.path(), &spec).await;
            assert_eq!(merged.unwrap(), tip);
            // As the target too.
            let into = f
                .git
                .merge_spec(&f.ctx, f.path(), "main", &branch, MergeMode::FfOnly)
                .await;
            assert_eq!(into.unwrap().into_commit, tip);

            let deleted = f
                .git
                .delete_branch(&f.ctx, &repo, &branch, Some(&tip), true, MARK)
                .await;
            assert!(
                matches!(deleted, Ok(BranchDelete::Deleted)),
                "{bytes}: {deleted:?}"
            );
            assert_eq!(heads(&f), "refs/heads/main");
        }

        // Git itself takes the longer name, and Atrium refuses it.
        let branch = name(MAX_REF_BYTES + 1, unit);
        let made = f
            .git
            .create_branch(&f.ctx, &repo, &branch, "main", MARK)
            .await;
        assert!(matches!(made, Err(GitError::Invalid(_))), "{made:?}");
        assert_eq!(heads(&f), "refs/heads/main");
        f.cmd(&["branch", &branch]);
        let was = heads(&f);
        let tip = f.cmd(&["rev-parse", "main"]);
        f.git.create_leaf(&repo, &path).unwrap();
        for result in [
            f.git
                .add_worktree(&f.ctx, &repo, &path, &branch)
                .await
                .map(|_| ()),
            f.git
                .merge_spec(&f.ctx, f.path(), &branch, "main", MergeMode::FfOnly)
                .await
                .map(|_| ()),
            f.git
                .delete_branch(&f.ctx, &repo, &branch, Some(&tip), false, MARK)
                .await
                .map(|_| ()),
        ] {
            assert!(matches!(result, Err(GitError::Invalid(_))), "{result:?}");
        }
        assert_eq!(heads(&f), was);
        std::fs::remove_dir(&path).unwrap();
        f.cmd(&["branch", "-D", &branch]);
    }
}
fn heads(f: &Fixture) -> String {
    f.cmd(&["for-each-ref", "--format=%(refname)", "refs/heads"])
}

const PROBE: &str = "ATRIUM_TEMP_PROBE";

/// The temp folder comes from the environment, so the test runs itself again
/// with one of its own, and gets it there. `None` in the first process, once
/// the other has passed and left nothing.
fn own_temp_folder(test: &str) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(PROBE) {
        return Some(dir.into());
    }
    let dir = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test])
        .env("TMPDIR", dir.path())
        .env(PROBE, dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(names(dir.path()), [""; 0]);
    None
}
fn names(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).unwrap();
    entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect()
}

/// Neither before git has read the list nor while a hook runs, however long
/// that takes, is there a file that a killed daemon would leave.
#[tokio::test]
async fn a_commit_has_no_file_in_the_temp_folder() {
    let Some(temp) = own_temp_folder("a_commit_has_no_file_in_the_temp_folder") else {
        return;
    };
    let f = Fixture::new();
    let seen = f.path().join("hooks/seen");
    let look = |when: &str| {
        let (temp, seen) = (temp.display(), seen.display());
        format!("{{ echo {when}; ls -A '{temp}'; }} >> '{seen}'")
    };
    f.hook("pre-commit", &format!("#!/bin/sh\n{}\n", look("hook")));
    let git = f.program(&format!(
        "#!/bin/sh\nif [ \"$1\" = commit ]; then {}; fi\nexec git \"$@\"\n",
        look("start")
    ));
    f.write("initial", "changed\n");
    f.write("new *", "new\n");
    f.write("other", "not selected\n");
    let request = f.request(&["initial", "new *"], "selected");
    let commit = git.commit(&f.ctx, f.path(), &request).await.unwrap();
    assert_eq!(std::fs::read_to_string(seen).unwrap(), "start\nhook\n");
    // Git read the whole list.
    let argv = ["show", "--format=", "--name-only", &commit];
    assert_eq!(f.cmd(&argv), "initial\nnew *");
    assert_eq!(f.cmd(&["status", "--porcelain"]), "?? other");
    assert_eq!(names(&temp), [""; 0]);
}

/// A fingerprint needs its folder until its last command. It goes with the
/// answer, a cancelled one's too, and while it is there its name says whose it
/// is.
#[tokio::test]
async fn a_fingerprint_removes_its_folder() {
    let Some(temp) = own_temp_folder("a_fingerprint_removes_its_folder") else {
        return;
    };
    let f = Fixture::new();
    f.write("initial", "changed\n");
    let started = f.path().join("hooks/started");
    let git = f.program(&format!(
        "#!/bin/sh\ncase \" $* \" in *' add '*) : > '{}'; exec sleep 60 ;; esac\nexec git \"$@\"\n",
        started.display()
    ));
    let cancel = async {
        support::wait_for(&started).await;
        let during = names(&temp);
        f.ctx.cancel.cancel();
        during
    };
    let (result, during) = tokio::join!(git.tree_fingerprint(&f.ctx, f.path()), cancel);
    assert!(
        matches!(result, Err(GitError::Cancelled { .. })),
        "{result:?}"
    );
    assert!(
        matches!(&during[..], [name] if name.starts_with("atrium-git-")),
        "{during:?}"
    );
    assert_eq!(names(&temp), [""; 0]);

    let ctx = atrium_git::GitCtx {
        cancel: Default::default(),
        ..f.ctx.clone()
    };
    f.git.tree_fingerprint(&ctx, f.path()).await.unwrap();
    assert_eq!(names(&temp), [""; 0]);
}
