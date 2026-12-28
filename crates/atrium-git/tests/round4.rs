//! Round 3's findings, and what their fixes must not break. The numbers are
//! those of `docs/agents/reviews/M2S1-02-git-round3.md`.
mod support;
use atrium_git::{Git, GitError};
use atrium_protocol::git::{CommitRequest, FileStatus, MergeMode};
use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt, fs::symlink};
use support::{Fixture, changed_lines, executable, wait_for};

fn mode(f: &Fixture, path: &str, mode: u32) {
    std::fs::set_permissions(f.path().join(path), std::fs::Permissions::from_mode(mode)).unwrap();
}
fn folder(f: &Fixture, path: &str) {
    std::fs::create_dir_all(f.path().join(path)).unwrap();
}
fn remove(f: &Fixture, path: &str) {
    let path = f.path().join(path);
    if path.is_dir() {
        std::fs::remove_dir_all(path).unwrap();
    } else {
        std::fs::remove_file(path).unwrap();
    }
}
/// `name-status` of HEAD against its parent.
fn committed(f: &Fixture) -> String {
    f.cmd(&["show", "--format=", "--name-status", "--no-renames", "HEAD"])
}
/// An index listing that ignores the cached file times.
fn index(f: &Fixture) -> String {
    f.cmd(&["ls-files", "--stage"])
}

// ---- 1, 2: the patch ----

#[tokio::test]
async fn names_with_spaces_and_prefix_settings_keep_their_hunks() {
    let f = Fixture::new();
    f.write("my file", "one\n");
    f.write("long name", "1\n2\n3\n4\n5\n6\n7\n8\n");
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-qm", "files"]);
    f.write("my file", "two\n");
    f.write("new file", "new\n");
    folder(&f, "my dir");
    f.cmd(&["mv", "long name", "my dir/c d.txt"]);
    f.write("my dir/c d.txt", "1\n2\n3\n4\n5\n6\n7\nacht\n");
    for setting in [
        None,
        Some(["diff.noprefix", "true"]),
        Some(["diff.mnemonicPrefix", "true"]),
        Some(["diff.dstPrefix", "somewhere/else/"]),
    ] {
        if let Some([key, value]) = setting {
            f.cmd(&["config", key, value]);
        }
        for (path, added, removed) in [
            ("my file", "two", "one"),
            ("new file", "new", ""),
            ("my dir/c d.txt", "acht", "8"),
        ] {
            let diff = f.diff(path).await.unwrap();
            let (plus, minus) = changed_lines(&diff);
            assert_eq!(plus, [added], "{path} {setting:?}");
            assert_eq!(minus.concat(), removed, "{path} {setting:?}");
        }
    }
}

#[tokio::test]
async fn lines_that_look_like_headers_are_shown() {
    let f = Fixture::new();
    f.write("query.sql", "-- old\nselect 1;\n");
    f.write("loop.c", "a;\nc;\n");
    f.write("many.sql", "-- comment\n".repeat(40_000));
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-qm", "files"]);
    f.write("query.sql", "select 1;\n");
    f.write("loop.c", "a;\n++ i;\nB\nc;\nd\n");
    f.write("many.sql", "");
    let diff = f.diff("query.sql").await.unwrap();
    assert_eq!(changed_lines(&diff), (vec![], vec!["-- old".to_owned()]));
    assert_eq!(diff.hunks[0].lines[1].old_no, Some(2));
    let diff = f.diff("loop.c").await.unwrap();
    assert_eq!(changed_lines(&diff).0, ["++ i;", "B", "d"]);
    let diff = f.diff("many.sql").await.unwrap();
    let removed = changed_lines(&diff).1;
    assert!(removed.len() > 1000);
    assert!(removed.iter().all(|line| line == "-- comment"));
    assert_eq!(
        removed.len() + diff.truncated_lines as usize,
        40_000,
        "every line is shown or counted"
    );
    assert_eq!(diff.truncated, diff.truncated_lines > 0);
}

/// Excluding what lies below a path would also hide where it came from.
#[tokio::test]
async fn a_file_that_replaced_its_own_folder_shows_its_rename() {
    let f = Fixture::new();
    folder(&f, "dir");
    let text = (0..20).map(|n| format!("line {n}\n")).collect::<String>();
    f.write("dir/a", &text);
    f.write("dir/b", "another file\n");
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-qm", "files"]);
    remove(&f, "dir");
    f.write("dir", text.replace("line 7\n", "seven\n"));
    let summary = f.summary().await;
    let file = summary
        .files
        .iter()
        .find(|file| file.path == "dir")
        .unwrap();
    assert_eq!(file.old_path.as_deref(), Some("dir/a"));
    let diff = f.diff("dir").await.unwrap();
    assert_eq!(
        changed_lines(&diff),
        (vec!["seven".to_owned()], vec!["line 7".to_owned()])
    );
}

// ---- 3, 9, 10: whose commit it is ----

/// The agent's commit lands just before git reads HEAD.
const FOREIGN_FIRST: &str = "#!/bin/sh\nif [ \"$1\" = commit ]; then git add other; git commit -qm agent; OUT; exit; fi\nexec git \"$@\"\n";

#[tokio::test]
async fn a_commit_on_top_of_a_foreign_one_is_unknown() {
    // Git's own answer, the same without it, and the agent's imitation of it.
    for (output, named) in [
        ("git \"$@\"", true),
        ("git \"$@\" > /dev/null", false),
        ("git \"$@\" | sed s/main/a]b/", true),
    ] {
        let f = Fixture::new();
        f.write("initial", "mine");
        f.write("other", "agent");
        let g = f.program(&FOREIGN_FIRST.replace("OUT", output));
        let request = f.request(&["initial"], "selected");
        let result = g.commit(&f.ctx, f.path(), &request).await;
        assert_eq!(f.cmd(&["log", "--format=%s", "-2"]), "selected\nagent");
        let Err(GitError::Unknown(message)) = result else {
            panic!("{result:?}");
        };
        assert_eq!(message.contains("on top of another"), named, "{message}");
    }
}

#[tokio::test]
async fn a_commit_whose_output_was_lost_needs_the_proof() {
    for (hook, ours) in [
        ("#!/bin/sh\nexit 0\n", true),
        ("#!/bin/sh\necho trailer >> \"$1\"\n", false),
    ] {
        let f = Fixture::new();
        f.write("initial", "mine");
        f.hook("commit-msg", hook);
        let g = f.program(
            "#!/bin/sh\n[ \"$1\" = commit ] && exec git \"$@\" > /dev/null\nexec git \"$@\"\n",
        );
        let request = f.request(&["initial"], "selected");
        let result = g.commit(&f.ctx, f.path(), &request).await;
        if ours {
            assert_eq!(result.unwrap(), f.cmd(&["rev-parse", "HEAD"]));
        } else {
            assert!(matches!(result, Err(GitError::Unknown(_))), "{result:?}");
        }
    }
}

#[tokio::test]
async fn the_commit_is_found_wherever_head_is() {
    for checkout in [
        vec!["checkout", "-q", "--detach"],
        vec!["checkout", "-qb", "a]b/(root-commit)"],
        vec!["config", "core.abbrev", "4"],
        vec!["config", "core.abbrev", "no"],
        vec!["config", "color.ui", "always"],
    ] {
        let f = Fixture::new();
        f.cmd(&checkout);
        f.write("initial", "mine");
        // The hook changes the message: only git's own output can tell.
        f.hook("commit-msg", "#!/bin/sh\necho trailer >> \"$1\"\n");
        let request = f.request(&["initial"], "a] b1234] subject");
        let made = f.git.commit(&f.ctx, f.path(), &request).await;
        assert_eq!(made.unwrap(), f.cmd(&["rev-parse", "HEAD"]), "{checkout:?}");
    }
}

#[tokio::test]
async fn an_amending_hook_returns_unknown_and_leaves_replacement_intact() {
    let f = Fixture::new();
    f.write("initial", "mine");
    f.hook(
        "post-commit",
        "#!/bin/sh\n[ -n \"$N\" ] && exit 0\nN=1 git commit -q --amend -m amended\nN=1 git commit -q --allow-empty -m bump\n",
    );
    let request = f.request(&["initial"], "selected");
    let result = f.git.commit(&f.ctx, f.path(), &request).await;
    let Err(GitError::Unknown(message)) = result else {
        panic!("expected Unknown for hook amendment under S5, got {result:?}");
    };
    assert!(
        message.contains("may have landed"),
        "uncertainty must be visible without claiming nothing landed: {message}"
    );
    let amended = f.cmd(&["rev-parse", "HEAD^"]);
    assert_eq!(f.cmd(&["show", "-s", "--format=%s", &amended]), "amended");
    assert_eq!(f.cmd(&["show", "-s", "--format=%s", "HEAD"]), "bump");
    assert_eq!(f.cmd(&["show", "HEAD^:initial"]), "mine");
}

#[tokio::test]
async fn an_interrupted_commit_is_recognized_after_gits_cleanup() {
    for (message, settings) in [
        ("Title  \n\n\nBody", vec![]),
        ("Title\r\n\r\nBody\r\n", vec![]),
        ("\n\nTitle", vec![]),
        ("# 12 fixed", vec![]),
        (
            "Déjà vu",
            vec![
                ["i18n.logOutputEncoding", "latin1"],
                ["i18n.commitEncoding", "latin1"],
            ],
        ),
        (
            "signed",
            vec![
                ["commit.gpgSign", "true"],
                ["log.showSignature", "true"],
                ["gpg.program", "./hooks/signer"],
            ],
        ),
    ] {
        let f = Fixture::new();
        let non_utf8 = if support::supports_non_utf8_filenames(f.path()) {
            std::ffi::OsString::from_vec(b"caf\xe9".to_vec())
        } else {
            std::ffi::OsString::from("café")
        };
        executable(&f.path().join("hooks/signer"), SIGNER);
        for [key, value] in &settings {
            f.cmd(&["config", key, value]);
        }
        f.write(&non_utf8, "new");
        f.hook(
            "post-commit",
            "#!/bin/sh\ntrap 'exit 0' TERM\n: > hooks/landed\nwhile :; do sleep 0.05; done\n",
        );
        let request = f.request(&[&non_utf8], message);
        let landed = f.path().join("hooks/landed");
        let commit = f.git.commit(&f.ctx, f.path(), &request);
        tokio::pin!(commit);
        let result = tokio::select! {
            result = &mut commit => panic!("commit ended before post-commit marker ({message:?}): {result:?}"),
            () = wait_for(&landed) => {
                f.ctx.cancel.cancel();
                commit.await
            }
        };
        assert_eq!(
            result.unwrap(),
            f.cmd(&["rev-parse", "HEAD"]),
            "{message:?}"
        );
        if !settings.is_empty() && message == "signed" {
            assert!(f.cmd(&["cat-file", "commit", "HEAD"]).contains("gpgsig"));
        }
    }
}
/// Answers like gpg, without a key.
const SIGNER: &str = "#!/bin/sh\ncat > /dev/null\nprintf '\\n[GNUPG:] SIG_CREATED D 1 8 00 0 0\\n' >&2\nprintf '%s\\n' '-----BEGIN PGP SIGNATURE-----' '' 'fake' '-----END PGP SIGNATURE-----'\n";

#[tokio::test]
async fn a_moved_head_leaves_no_intent_to_add_entry() {
    let f = Fixture::new();
    f.write("new", "mine");
    f.write("staged by the agent", "agent");
    f.write("other", "agent");
    // The agent also stages one of the selected files for itself.
    let g = f.program("#!/bin/sh\ncase \"$*\" in *--intent-to-add*) git \"$@\"; git add other; git commit -qm agent -- other; git add 'staged by the agent'; exit ;; esac\nexec git \"$@\"\n");
    let request = f.request(&["new", "staged by the agent"], "selected");
    let result = g.commit(&f.ctx, f.path(), &request).await;
    assert!(matches!(result, Err(GitError::HeadMoved)), "{result:?}");
    assert_eq!(
        f.cmd(&["status", "--porcelain"]),
        "A  \"staged by the agent\"\n?? new"
    );
}

// ---- 13: a file and a folder that trade places ----

#[tokio::test]
async fn a_file_that_became_a_folder_is_one_change() {
    for staged in [false, true] {
        let f = Fixture::new();
        remove(&f, "initial");
        folder(&f, "initial/deep");
        f.write("initial/deep/x", "x\n");
        f.write("initial/y", "y\n");
        if staged {
            f.cmd(&["add", "-A"]);
        }
        let before = index(&f);
        for partial in [
            vec!["initial/deep/x"],
            vec!["initial"],
            vec!["initial/deep/x", "initial/y"],
        ] {
            let request = f.request(&partial, "partial");
            let result = f.git.commit(&f.ctx, f.path(), &request).await;
            assert!(
                matches!(result, Err(GitError::Invalid(_))),
                "{partial:?} {result:?}"
            );
        }
        assert_eq!(index(&f), before);
        // Both sides are in the changes view, so both can be opened.
        let removed = changed_lines(&f.diff("initial").await.unwrap()).1;
        assert_eq!(removed, ["initial"]);
        let request = f.request(&["initial", "initial/deep/x"], "both");
        f.git.commit(&f.ctx, f.path(), &request).await.unwrap();
        assert_eq!(committed(&f), "D\tinitial\nA\tinitial/deep/x");
        let left = if staged {
            "A  initial/y"
        } else {
            "?? initial/y"
        };
        assert_eq!(f.cmd(&["status", "--porcelain"]), left);
    }
}

#[tokio::test]
async fn a_folder_that_became_a_file_is_one_change() {
    // The link leads to a folder with a file of the same name: git would look
    // through it and take `dir/a` for a file that is still there.
    for link in [false, true] {
        for staged in [false, true] {
            let f = Fixture::new();
            folder(&f, "dir");
            folder(&f, "other");
            f.write("dir/a", "a\n");
            f.write("dir/b", "b\n");
            f.write("other/a", "another a\n");
            f.cmd(&["add", "."]);
            f.cmd(&["commit", "-qm", "folders"]);
            remove(&f, "dir");
            if link {
                symlink("other", f.path().join("dir")).unwrap();
            } else {
                f.write("dir", "file\n");
            }
            if staged {
                f.cmd(&["add", "-A"]);
            }
            let before = index(&f);
            let mut partial = vec![vec!["dir"], vec!["dir", "dir/a"]];
            if link {
                partial.push(vec!["dir/a"]);
            }
            for partial in partial {
                let request = f.request(&partial, "partial");
                let result = f.git.commit(&f.ctx, f.path(), &request).await;
                assert!(
                    matches!(result, Err(GitError::Invalid(_))),
                    "{partial:?} {result:?}"
                );
            }
            assert_eq!(index(&f), before);
            let all = f.request(&["dir", "dir/a", "dir/b"], "all");
            f.hook("pre-commit", "#!/bin/sh\nexit 1\n");
            let result = f.git.commit(&f.ctx, f.path(), &all).await;
            assert!(
                matches!(result, Err(GitError::Failed { cleaned: true, .. })),
                "{result:?}"
            );
            assert_eq!(index(&f), before, "the index is put back");
            remove(&f, ".git/hooks/pre-commit");
            f.git.commit(&f.ctx, f.path(), &all).await.unwrap();
            assert_eq!(committed(&f), "A\tdir\nD\tdir/a\nD\tdir/b");
            assert_eq!(f.cmd(&["status", "--porcelain"]), "");
        }
    }
}

#[tokio::test]
async fn a_staged_folder_deletion_is_not_a_file_id() {
    let f = Fixture::new();
    folder(&f, "dir");
    f.write("dir/a", "a\n");
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-qm", "dir"]);
    f.cmd(&["rm", "-rq", "dir"]);
    let result = f.diff("dir").await;
    assert!(matches!(result, Err(GitError::Invalid(_))), "{result:?}");
    let request = f.request(&["dir"], "dir");
    let result = f.git.commit(&f.ctx, f.path(), &request).await;
    assert!(matches!(result, Err(GitError::Invalid(_))), "{result:?}");
}

/// One deleted file and two copies of it: git calls one of them a copy, which
/// has two names in the listing like a rename.
#[tokio::test]
async fn a_staged_copy_does_not_confuse_the_rename_check() {
    let f = Fixture::new();
    f.write("Really", "text\n");
    f.cmd(&["mv", "initial", "copy1"]);
    std::fs::copy(f.path().join("copy1"), f.path().join("README")).unwrap();
    f.cmd(&["add", "copy1", "README"]);
    let request = f.request(&["Really"], "one");
    f.git.commit(&f.ctx, f.path(), &request).await.unwrap();
    assert_eq!(committed(&f), "A\tReally");
}

/// Git pairs equal files in the order of their names. With only some of them
/// selected that order changes, and another file seems to be the partner.
#[tokio::test]
async fn one_of_several_equal_renames_is_complete() {
    for text in ["", "the same\n"] {
        for staged in [vec![], vec!["new2"], vec!["new1", "new2", "new3"]] {
            let prepare = || {
                let f = Fixture::new();
                for n in 1..=3 {
                    f.write(format!("old{n}"), text);
                }
                f.cmd(&["add", "."]);
                f.cmd(&["commit", "-qm", "equal files"]);
                for n in 1..=3 {
                    let old = f.path().join(format!("old{n}"));
                    std::fs::rename(old, f.path().join(format!("new{n}"))).unwrap();
                }
                if !staged.is_empty() {
                    f.cmd(&[&["add", "-u"], &["."][..]].concat());
                    f.cmd(&[&["add"], &staged[..]].concat());
                }
                f
            };
            for n in ["1", "2", "3"] {
                let f = prepare();
                let (old, new) = (format!("old{n}"), format!("new{n}"));
                let summary = f.summary().await;
                let shown = summary.files.iter().find(|file| file.path == new).unwrap();
                assert_eq!(shown.old_path.as_deref(), Some(&*old));
                let request = f.request(&[&old, &new], "one");
                let result = f.git.commit(&f.ctx, f.path(), &request).await;
                result.unwrap_or_else(|e| panic!("{text:?} {staged:?} {n} {e:?}"));
                assert_eq!(committed(&f), format!("A\t{new}\nD\t{old}"));
            }
            // A half is still one, whatever else is selected.
            for half in [
                vec!["new2"],
                vec!["new2", "new3", "old2"],
                vec!["new1", "new2", "new3", "old1", "old3"],
            ] {
                let f = prepare();
                let request = f.request(&half, "half");
                let result = f.git.commit(&f.ctx, f.path(), &request).await;
                assert!(
                    matches!(result, Err(GitError::Invalid(_))),
                    "{staged:?} {half:?} {result:?}"
                );
            }
        }
    }
}

// ---- 5, 6: the snapshot ----

#[tokio::test]
async fn one_unreadable_file_leaves_the_deletions_alone() {
    let f = Fixture::new();
    for n in 0..200 {
        f.write(format!("gone{n:03}"), format!("one {n}\ntwo\n"));
    }
    f.write("closed", "x\n");
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-qm", "files"]);
    for n in 0..200 {
        remove(&f, &format!("gone{n:03}"));
    }
    f.write("closed", "different\n");
    mode(&f, "closed", 0);
    let before = f.processes();
    let summary = f.summary().await;
    let count = f.processes() - before;
    assert!(count < 25, "{count} processes");
    assert_eq!(summary.files.len(), 201);
    assert_eq!(summary.deletions, 400);
    for file in &summary.files {
        let expected = match file.path.as_str() {
            "closed" => (FileStatus::Modified, 0),
            _ => (FileStatus::Deleted, 2),
        };
        assert_eq!((file.status, file.deletions), expected, "{}", file.path);
    }
    let diff = f.diff("gone007").await.unwrap();
    assert_eq!(changed_lines(&diff).1, ["one 7", "two"]);
    assert!(f.diff("closed").await.unwrap().hunks.is_empty());
}

/// However many files can't be read, the cost of a read stays bounded, and
/// the files that can be read keep their content.
#[tokio::test]
async fn many_unreadable_files_have_a_bounded_cost() {
    for filter in [false, true] {
        let f = Fixture::new();
        for n in 0..400 {
            f.write(format!("bad{n:03}"), "x\n");
        }
        for n in 0..20 {
            f.write(format!("good{n:02}"), "good\n");
        }
        if filter {
            f.write(".gitattributes", "bad* filter=lfs\n");
            f.cmd(&["config", "filter.lfs.clean", "git-lfs-is-not-installed"]);
            f.cmd(&["config", "filter.lfs.required", "true"]);
        } else {
            for n in 0..400 {
                mode(&f, &format!("bad{n:03}"), 0);
            }
        }
        let before = f.processes();
        let summary = f.summary().await;
        let count = f.processes() - before;
        assert!(count < 90, "{count} processes, filter {filter}");
        assert_eq!(summary.files.len(), 420 + usize::from(filter));
        for file in &summary.files {
            assert_eq!(file.status, FileStatus::Untracked, "{}", file.path);
            let expected = u32::from(!file.path.starts_with("bad"));
            assert_eq!(file.additions, expected, "{}", file.path);
        }
    }
}

#[tokio::test]
async fn only_what_git_calls_deleted_is_deleted() {
    let f = Fixture::new();
    for name in ["d", "replaced"] {
        folder(&f, name);
        f.write(format!("{name}/x"), "x\n");
    }
    f.write("assumed", "x\n");
    f.write("gone", "x\n");
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-qm", "files"]);
    f.cmd(&["update-index", "--assume-unchanged", "assumed"]);
    for name in ["assumed", "gone", "replaced"] {
        remove(&f, name);
    }
    symlink("initial", f.path().join("replaced")).unwrap();
    mode(&f, "d", 0);
    let mut seen = Vec::new();
    // The second time, git can't read another file either.
    for closed in [false, true] {
        if closed {
            f.write("closed", "x");
            mode(&f, "closed", 0);
        }
        let summary = f.summary().await;
        let files = summary.files.iter();
        seen.push(
            files
                .map(|file| format!("{:?} {}", file.status, file.path))
                .collect::<Vec<_>>(),
        );
    }
    mode(&f, "d", 0o700);
    let mut expected = vec![
        "Deleted gone".to_owned(),
        "Untracked replaced".to_owned(),
        "Deleted replaced/x".to_owned(),
    ];
    assert_eq!(seen[0], expected);
    expected.push("Untracked closed".to_owned());
    assert_eq!(seen[1], expected);
}

/// A folder git can't look into isn't a rename's source either.
#[tokio::test]
async fn an_unreadable_folder_does_not_turn_a_new_file_into_a_rename() {
    let f = Fixture::new();
    folder(&f, "d");
    f.write("d/x", "a text that is long enough\n");
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-qm", "files"]);
    f.write("new", "a text that is long enough\n");
    mode(&f, "d", 0);
    let request = f.request(&["new"], "new");
    let result = f.git.commit(&f.ctx, f.path(), &request).await;
    mode(&f, "d", 0o700);
    result.unwrap();
    assert_eq!(committed(&f), "A\tnew");
}

#[tokio::test]
async fn reads_leave_no_split_index_behind() {
    let f = Fixture::new();
    for n in 0..100 {
        f.write(format!("file{n}"), "x\n");
    }
    f.cmd(&["config", "core.splitIndex", "true"]);
    let names = || {
        let entries = std::fs::read_dir(f.path().join(".git")).unwrap();
        let mut names: Vec<_> = entries.map(|e| e.unwrap().file_name()).collect();
        names.sort();
        names
    };
    let before = names();
    f.git.tree_fingerprint(&f.ctx, f.path()).await.unwrap();
    assert_eq!(f.summary().await.files.len(), 100);
    assert_eq!(names(), before);
}

#[tokio::test]
async fn files_outside_a_sparse_checkout_are_listed_like_git_status_does() {
    let f = Fixture::new();
    for name in ["in", "out"] {
        folder(&f, name);
        f.write(format!("{name}/tracked"), "x\n");
    }
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-qm", "files"]);
    f.cmd(&["sparse-checkout", "set", "in"]);
    folder(&f, "out");
    f.write("out/new", "new\n");
    let summary = f.summary().await;
    let names: Vec<_> = summary.files.iter().map(|file| &file.path).collect();
    assert_eq!(names, ["out/new"]);
    assert_eq!(summary.additions, 1);
}

// ---- 7, 8, 14: merge ----

fn worker(f: &Fixture) {
    f.cmd(&["checkout", "-qb", "worker"]);
    f.write("worker", "w\n");
    f.cmd(&["add", "worker"]);
    f.cmd(&["commit", "-qm", "worker"]);
    f.cmd(&["checkout", "-q", "main"]);
}

#[tokio::test]
async fn a_merged_branch_is_a_blocker() {
    for mode in [MergeMode::NoFf, MergeMode::FfOnly] {
        let f = Fixture::new();
        worker(&f);
        f.cmd(&["merge", "-q", "--no-ff", "-m", "merge", "worker"]);
        let spec = f
            .git
            .merge_spec(&f.ctx, f.path(), "worker", "main", mode)
            .await
            .unwrap();
        assert!(
            spec.blockers
                .contains(&"the branch is already merged".into()),
            "{:?}",
            spec.blockers
        );
        assert!(matches!(
            f.git.merge(&f.ctx, f.path(), &spec).await,
            Err(GitError::Precondition(_))
        ));
    }
}

#[tokio::test]
async fn a_merge_is_found_below_what_a_hook_commits() {
    for mode in [MergeMode::NoFf, MergeMode::FfOnly] {
        let f = Fixture::new();
        worker(&f);
        f.hook(
            "post-merge",
            "#!/bin/sh\necho 1.1 > version\ngit add version\ngit commit -qm bump\n",
        );
        let spec = f
            .git
            .merge_spec(&f.ctx, f.path(), "worker", "main", mode)
            .await
            .unwrap();
        let made = f.git.merge(&f.ctx, f.path(), &spec).await.unwrap();
        assert_eq!(made, f.cmd(&["rev-parse", "HEAD^"]));
        if mode == MergeMode::FfOnly {
            assert_eq!(made, spec.branch_commit);
        }
    }
}

/// With a fast-forward, only the checked out branch tells a merge into `main`
/// from one into another branch at the same commit.
#[tokio::test]
async fn a_fast_forward_of_another_branch_is_not_the_merge() {
    let f = Fixture::new();
    f.cmd(&["branch", "elsewhere"]);
    worker(&f);
    let spec = f
        .git
        .merge_spec(&f.ctx, f.path(), "worker", "main", MergeMode::FfOnly)
        .await
        .unwrap();
    let g =
        f.program("#!/bin/sh\n[ \"$1\" = merge ] && git checkout -q elsewhere\nexec git \"$@\"\n");
    let result = g.merge(&f.ctx, f.path(), &spec).await;
    assert_eq!(
        f.cmd(&["rev-parse", "elsewhere"]),
        spec.branch_commit,
        "git merged somewhere"
    );
    assert!(matches!(result, Err(GitError::Unknown(_))), "{result:?}");
}

/// The four controls come from the daemon's own environment, not from the one
/// it passes on: the test runs itself with them set.
#[tokio::test]
async fn pathspec_controls_of_the_daemon_do_not_reach_hooks() {
    const PROBE: &str = "ATRIUM_PATHSPEC_PROBE";
    if std::env::var_os(PROBE).is_none() {
        for control in ["LITERAL", "GLOB", "NOGLOB", "ICASE"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "pathspec_controls_of_the_daemon_do_not_reach_hooks",
                ])
                .env(PROBE, "1")
                .env(format!("GIT_{control}_PATHSPECS"), "1")
                .stdout(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(status.success(), "{control}");
        }
        return;
    }
    let f = Fixture::new();
    f.write("initial", "changed");
    f.hook(
        "pre-commit",
        "#!/bin/sh\nenv | grep PATHSPECS >&2 && exit 1\nexit 0\n",
    );
    let request = f.request(&["initial"], "selected");
    f.git.commit(&f.ctx, f.path(), &request).await.unwrap();
}

// ---- 4, 11, 15: worktrees and discovery ----

/// `Git` with its data folder outside the repository's parent.
fn git_beside(f: &Fixture, data: &std::path::Path) -> Git {
    Git::new(
        None,
        f.base_env(),
        data.join("empty-hooks"),
        f.recorder.clone(),
    )
}

#[tokio::test]
async fn worktrees_of_a_separate_git_dir_can_be_made_and_removed() {
    let f = Fixture::new();
    let data = tempfile::tempdir().unwrap();
    let parent = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let main = parent.path().join("main");
    let metadata = parent.path().join("metadata");
    let argv = ["init", "-qb", "main", "--separate-git-dir"];
    f.cmd(
        &[
            &argv[..],
            &[metadata.to_str().unwrap(), main.to_str().unwrap()],
        ]
        .concat(),
    );
    f.at(&main, &["commit", "-q", "--allow-empty", "-m", "initial"]);
    f.at(&main, &["branch", "worker"]);
    let git = git_beside(&f, data.path());
    let repo = git.discover(&f.ctx, &main).await.unwrap().repo;
    let leaf = parent.path().join("leaf");
    match git.create_leaf(&repo, &leaf) {
        Ok(_) => (),
        Err(GitError::Precondition(_)) => return, // This host's folders aren't safe ancestors.
        Err(e) => panic!("{e:?}"),
    }
    let entry = git.add_worktree(&f.ctx, &repo, &leaf, "worker").await;
    assert_eq!(entry.unwrap().branch.as_deref(), Some("worker"));
    let tree = support::owned(&git, &repo, &leaf);
    git.remove_worktree(&f.ctx, &repo, &leaf, tree, false)
        .await
        .unwrap();
    assert!(!leaf.exists());
}

#[tokio::test]
async fn a_missing_main_checkout_is_a_precondition() {
    let f = Fixture::new();
    let superproject = f.path().join("hooks/super");
    f.cmd(&["init", "-q", superproject.to_str().unwrap()]);
    let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q"];
    f.at(
        &superproject,
        &[&add[..], &[f.path().to_str().unwrap(), "sub"]].concat(),
    );
    let linked = f.path().join("hooks/linked");
    f.at(
        &superproject.join("sub"),
        &["worktree", "add", "-q", linked.to_str().unwrap()],
    );
    std::fs::remove_dir_all(superproject.join("sub")).unwrap();
    let result = f.git.discover(&f.ctx, &linked).await;
    assert!(
        matches!(&result, Err(GitError::Precondition(s)) if s.contains("main checkout")),
        "{result:?}"
    );
}

/// An unborn branch has no parent to look for.
#[tokio::test]
async fn the_first_commit_can_be_claimed() {
    let f = Fixture::new();
    let repo = f.path().join("hooks/unborn");
    f.cmd(&["init", "-q", repo.to_str().unwrap()]);
    std::fs::write(repo.join("first"), "first").unwrap();
    let request = CommitRequest {
        files: vec![Fixture::id("first")],
        message: "first".into(),
        expected_head: None,
    };
    let made = f.git.commit(&f.ctx, &repo, &request).await.unwrap();
    assert_eq!(made, f.at(&repo, &["rev-parse", "HEAD"]));
}

#[tokio::test]
async fn hook_stdout_lines_do_not_hide_gits_commit_summary() {
    let f = Fixture::new();
    f.write("initial", "mine");
    f.hook(
        "pre-commit",
        "#!/bin/sh\necho '[lint] checked 1 file'\necho '[INFO DEAD] ok'\n",
    );
    f.hook(
        "commit-msg",
        "#!/bin/sh\necho 'Signed-off-by: Test' >> \"$1\"\n",
    );
    f.hook(
        "post-commit",
        "#!/bin/sh\n[ -n \"$N\" ] && exit 0\nN=1 git commit --allow-empty -m bump\n",
    );
    let request = f.request(&["initial"], "selected");
    let made = f.git.commit(&f.ctx, f.path(), &request).await.unwrap();
    assert_eq!(made, f.cmd(&["rev-parse", "HEAD^"]));
    assert!(
        f.cmd(&["show", "-s", "--format=%B", &made])
            .contains("selected")
    );
}

#[tokio::test]
async fn diff_renames_copies_does_not_mix_source_hunks_into_file_diff() {
    let f = Fixture::new();
    let body = (0..20).map(|n| format!("line {n}\n")).collect::<String>();
    f.write("source", &body);
    f.cmd(&["add", "source"]);
    f.cmd(&["commit", "-qm", "source"]);
    f.cmd(&["config", "diff.renames", "copies"]);
    f.write("source", body.replace("line 2\n", "SOURCE_EDIT\n"));
    f.write("copied", body.replace("line 18\n", "COPY_EDIT\n"));
    let summary = f.summary().await;
    let copied = summary
        .files
        .iter()
        .find(|file| file.path == "copied")
        .unwrap();
    assert_eq!(copied.status, FileStatus::Untracked);
    assert_eq!(copied.old_path, None);
    let diff = f.diff("copied").await.unwrap();
    let (plus, minus) = changed_lines(&diff);
    assert!(
        !plus.iter().any(|l| l.contains("SOURCE_EDIT")) && !minus.iter().any(|l| l == "line 2"),
        "source hunks leaked into copied diff: +{plus:?} -{minus:?}"
    );
    assert!(
        plus.iter().any(|l| l.contains("COPY_EDIT")),
        "copied diff missing its own edit: +{plus:?} -{minus:?}"
    );
}

#[tokio::test]
async fn rename_whose_old_path_became_a_folder_shows_only_the_destination() {
    let f = Fixture::new();
    let body = (0..20).map(|n| format!("line {n}\n")).collect::<String>();
    f.write("old", &body);
    f.cmd(&["add", "old"]);
    f.cmd(&["commit", "-qm", "old"]);
    remove(&f, "old");
    folder(&f, "old");
    f.write("old/child", "CHILD_ONLY_CONTENT\n");
    f.write("moved", body.replace("line 7\n", "MOVED_EDIT\n"));
    let summary = f.summary().await;
    let moved = summary
        .files
        .iter()
        .find(|file| file.path == "moved")
        .unwrap();
    assert_eq!(moved.old_path.as_deref(), Some("old"));
    let diff = f.diff("moved").await.unwrap();
    let (plus, minus) = changed_lines(&diff);
    assert_eq!(plus, ["MOVED_EDIT"]);
    assert_eq!(minus, ["line 7"]);
}

#[tokio::test]
async fn separate_git_dir_via_symlink_discovers_main_checkout() {
    let f = Fixture::new();
    let parent = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let real = parent.path().join("real");
    let link = parent.path().join("link");
    std::fs::create_dir(&real).unwrap();
    symlink(&real, &link).unwrap();
    let main = real.join("main");
    let metadata = real.join("metadata");
    let argv = ["init", "-qb", "main", "--separate-git-dir"];
    f.cmd(
        &[
            &argv[..],
            &[metadata.to_str().unwrap(), main.to_str().unwrap()],
        ]
        .concat(),
    );
    f.at(&main, &["commit", "-q", "--allow-empty", "-m", "initial"]);
    let info = f
        .git
        .discover(&f.ctx, &link.join("main"))
        .await
        .expect("discover via symlinked path");
    assert!(info.is_main);
    assert_eq!(info.repo.main, std::fs::canonicalize(&main).unwrap());
    assert_eq!(
        info.repo.common_dir,
        std::fs::canonicalize(&metadata).unwrap()
    );
    let entries = f.git.worktrees(&f.ctx, &info.repo).await.unwrap();
    assert_eq!(entries[0].path, info.repo.main);
}

#[tokio::test]
async fn one_fatal_filter_leaves_deletions_intact() {
    let f = Fixture::new();
    for n in 0..200 {
        f.write(format!("gone{n:03}"), format!("one {n}\ntwo\n"));
    }
    f.write("bad", "x\n");
    f.write(".gitattributes", "bad filter=broken\n");
    f.cmd(&["add", "."]);
    f.cmd(&["commit", "-qm", "files"]);
    f.cmd(&["config", "filter.broken.clean", "false"]);
    f.cmd(&["config", "filter.broken.required", "true"]);
    for n in 0..200 {
        remove(&f, &format!("gone{n:03}"));
    }
    f.write("bad", "changed\n");
    let before = f.processes();
    let summary = f.summary().await;
    let count = f.processes() - before;
    assert!(count < 30, "{count} processes");
    assert_eq!(summary.files.len(), 201);
    assert_eq!(summary.deletions, 400);
    let diff = f.diff("gone007").await.unwrap();
    assert_eq!(changed_lines(&diff).1, ["one 7", "two"]);
    assert!(f.diff("bad").await.unwrap().hunks.is_empty());
}
