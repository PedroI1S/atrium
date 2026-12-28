//! Round 5 review findings (1 and 2) and Astra escalation regressions.
mod support;
use atrium_git::{Git, GitError};
use atrium_protocol::git::{DiffContext, DiffScope, FileStatus};
use atrium_protocol::limits::COMMAND_DEADLINE;
use std::ffi::OsString;
use std::time::{Duration, Instant};
use support::{Fixture, changed_lines, executable, wait_for};

/// Single-token filter using only POSIX shell builtins so it works even under
/// an empty `PATH=""`. Rejects content containing `FAIL`, otherwise passes
/// through unchanged.
const MIXED_STDIN_FILTER: &str = "#!/bin/sh\n\
out=\"\"\n\
while IFS= read -r line; do\n\
    case \"$line\" in *FAIL*) exit 1 ;; esac\n\
    out=\"${out}${line}\n\
\"\n\
done\n\
printf '%s' \"$out\"\n";

/// Builds an isolated `Git` instance with per-test environment overrides (no
/// process-wide environment mutation).
fn git_with_env(
    f: &Fixture,
    program: Option<std::path::PathBuf>,
    extra: &[(&str, OsString)],
) -> Git {
    let mut env = f.base_env();
    for (key, value) in extra {
        env.retain(|(existing, _)| existing != *key);
        env.push((OsString::from(key), value.clone()));
    }
    Git::new(program, env, f.path().join("hooks"), f.recorder.clone())
}

fn disable_reflogs(f: &Fixture) {
    f.cmd(&["config", "core.logAllRefUpdates", "false"]);
    let _ = std::fs::remove_dir_all(f.path().join(".git/logs"));
}

// ---- Finding 1: S5 replacement attribution ----

#[tokio::test]
async fn foreign_amend_removing_requested_change_is_unknown_and_leaves_index_intact() {
    let f = Fixture::new();
    f.write("initial", "mine\n");
    f.write("newfile", "new\n");
    f.write("other", "foreign\n");
    f.write("keep_staged", "staged\n");
    f.cmd(&["add", "keep_staged"]);

    // After our commit lands, another operation reverts `initial` and `newfile`,
    // commits only `other` via `--amend`, and leaves an intent-to-add entry for
    // `newfile` plus `keep_staged` in the index. Atrium must return Unknown and
    // leave both the replacement commit and the index untouched.
    let g = f.program(
        "#!/bin/sh\n\
         if [ \"$1\" = commit ]; then\n\
             git \"$@\"\n\
             rc=$?\n\
             git checkout -q HEAD^ -- initial\n\
             git rm -qf --cached newfile\n\
             git add other\n\
             git commit -q --amend -m foreign\n\
             git add -N newfile\n\
             exit $rc\n\
         fi\n\
         exec git \"$@\"\n",
    );
    let req = f.request(&["initial", "newfile"], "selected");
    let result = g.commit(&f.ctx, f.path(), &req).await;
    let Err(GitError::Unknown(message)) = result else {
        panic!("expected Unknown for foreign amend, got {result:?}");
    };
    assert!(
        message.contains("may have landed"),
        "expected uncertainty message, got: {message}"
    );
    assert_eq!(f.cmd(&["show", "-s", "--format=%s", "HEAD"]), "foreign");
    assert_eq!(
        f.cmd(&["show", "--format=", "--name-only", "HEAD"]),
        "keep_staged\nother"
    );
    assert_eq!(f.cmd(&["show", "HEAD:initial"]), "initial");
    assert_eq!(f.cmd(&["show", "HEAD:other"]), "foreign");
    // The intent-to-add entry created after the replacement must remain intact.
    let status = f.cmd(&["status", "--porcelain"]);
    assert!(
        status.contains(" A newfile") || status.contains("AM newfile"),
        "index was unexpectedly altered: {status:?}"
    );
}

#[tokio::test]
async fn disabled_reflogs_fixed_author_foreign_soft_reset_recommit_is_unknown() {
    let f = Fixture::new();
    disable_reflogs(&f);
    f.write("initial", "mine\n");

    let wrapper = f.path().join("hooks/git-wrapper");
    executable(
        &wrapper,
        "#!/bin/sh\n\
         if [ \"$1\" = commit ]; then\n\
             git \"$@\"\n\
             rc=$?\n\
             git reset --soft -q HEAD^\n\
             git commit -qm foreign\n\
             exit $rc\n\
         fi\n\
         exec git \"$@\"\n",
    );
    let g = git_with_env(
        &f,
        Some(wrapper),
        &[
            ("GIT_AUTHOR_DATE", OsString::from("1700000000 +0000")),
            ("GIT_COMMITTER_DATE", OsString::from("1700000000 +0000")),
        ],
    );
    let req = f.request(&["initial"], "selected");
    let result = g.commit(&f.ctx, f.path(), &req).await;
    let Err(GitError::Unknown(message)) = result else {
        panic!("expected Unknown for foreign soft-reset recommit, got {result:?}");
    };
    assert!(
        message.contains("may have landed"),
        "expected uncertainty message, got: {message}"
    );
    assert_eq!(f.cmd(&["show", "-s", "--format=%s", "HEAD"]), "foreign");
    assert_eq!(f.cmd(&["show", "HEAD:initial"]), "mine");
    assert_eq!(f.cmd(&["status", "--porcelain"]), "");
}

#[tokio::test]
async fn genuine_post_commit_hook_amendments_are_unknown_and_intact_with_reflogs_on_and_off() {
    for reflogs in [true, false] {
        for add_file in [false, true] {
            let f = Fixture::new();
            if !reflogs {
                disable_reflogs(&f);
            }
            f.write("initial", "mine\n");
            let hook_body = if add_file {
                "#!/bin/sh\n\
                 [ -n \"$N\" ] && exit 0\n\
                 printf 'gen\\n' > generated\n\
                 N=1 git add generated\n\
                 N=1 git commit -q --amend --no-edit\n\
                 printf 'after\\n' > post_staged\n\
                 N=1 git add post_staged\n"
            } else {
                "#!/bin/sh\n\
                 [ -n \"$N\" ] && exit 0\n\
                 N=1 git commit -q --amend -m amended\n\
                 printf 'after\\n' > post_staged\n\
                 N=1 git add post_staged\n"
            };
            f.hook("post-commit", hook_body);
            let req = f.request(&["initial"], "selected");
            let result = f.git.commit(&f.ctx, f.path(), &req).await;
            let Err(GitError::Unknown(message)) = result else {
                panic!("reflogs={reflogs} add_file={add_file}: expected Unknown, got {result:?}");
            };
            assert!(
                message.contains("may have landed"),
                "reflogs={reflogs} add_file={add_file}: {message}"
            );
            assert_eq!(f.cmd(&["show", "HEAD:initial"]), "mine");
            if add_file {
                assert_eq!(f.cmd(&["show", "HEAD:generated"]), "gen");
                assert_eq!(f.cmd(&["show", "-s", "--format=%s", "HEAD"]), "selected");
            } else {
                assert_eq!(f.cmd(&["show", "-s", "--format=%s", "HEAD"]), "amended");
            }
            assert_eq!(
                f.cmd(&["status", "--porcelain"]),
                "A  post_staged",
                "reflogs={reflogs} add_file={add_file}: post-hook index must remain intact"
            );
        }
    }
}

// ---- Finding 2: missing-filter resolution, narrow shortcut, real diff content ----

async fn assert_good_and_bad_diff(
    git: &Git,
    f: &Fixture,
    scope: DiffScope,
    base: Option<&str>,
    label: &str,
) {
    let index_before = std::fs::read(f.path().join(".git/index")).unwrap();
    let summary = git
        .diff_summary(&f.ctx, f.path(), scope, base)
        .await
        .unwrap_or_else(|e| panic!("{label} ({scope:?}) summary failed: {e:?}"));
    let good = summary
        .files
        .iter()
        .find(|file| file.path == "zz-good.dat")
        .unwrap_or_else(|| panic!("{label}: zz-good.dat missing from summary"));
    assert_eq!(good.status, FileStatus::Untracked, "{label}");
    assert_eq!(
        (good.additions, good.deletions),
        (1, 0),
        "{label}: zz-good.dat must not be falsely +0 -0"
    );
    let bad = summary
        .files
        .iter()
        .find(|file| file.path == "bad.dat")
        .unwrap_or_else(|| panic!("{label}: bad.dat missing from summary"));
    assert_eq!((bad.additions, bad.deletions), (0, 0), "{label}");

    let good_diff = git
        .file_diff(
            &f.ctx,
            f.path(),
            scope,
            base,
            &Fixture::id("zz-good.dat"),
            DiffContext::Lines { n: 3 },
        )
        .await
        .unwrap_or_else(|e| panic!("{label} ({scope:?}) file_diff failed: {e:?}"));
    assert!(!good_diff.truncated, "{label}");
    assert_eq!(
        changed_lines(&good_diff),
        (vec!["good line".to_owned()], vec![]),
        "{label}: actual hunk content must match"
    );
    let bad_diff = git
        .file_diff(
            &f.ctx,
            f.path(),
            scope,
            base,
            &Fixture::id("bad.dat"),
            DiffContext::Lines { n: 3 },
        )
        .await
        .unwrap();
    assert!(bad_diff.hunks.is_empty(), "{label}");
    assert_eq!(
        std::fs::read(f.path().join(".git/index")).unwrap(),
        index_before,
        "{label}: real index must stay untouched"
    );
}

#[tokio::test]
async fn missing_filter_resolves_relative_empty_absolute_and_mixed_path_entries() {
    let cases = [
        (
            "relative",
            "hooks/bin/mixedfilter",
            "hooks/bin:/usr/bin:/bin",
        ),
        ("empty-leading", "mixedfilter", ":/usr/bin:/bin"),
        ("empty-trailing", "mixedfilter", "/usr/bin:/bin:"),
        ("empty-middle", "mixedfilter", "/usr/bin::/bin"),
        ("empty-only", "mixedfilter", ""),
        (
            "mixed-relative",
            "hooks/bin/mixedfilter",
            "/no-such-atrium:no/such/rel:hooks/bin:/usr/bin:/bin",
        ),
        ("mixed-empty", "mixedfilter", "no/such/rel::/usr/bin:/bin"),
    ];
    for (label, rel_exec, path_value) in cases {
        let f = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f.path());
        if rel_exec == "mixedfilter" {
            f.write(
                ".git/info/exclude",
                "/hooks/\n/home/\n/template/\n/mixedfilter\n",
            );
        }
        executable(&f.path().join(rel_exec), MIXED_STDIN_FILTER);
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "mixedfilter"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);
        f.write("bad.dat", "FAIL\n");
        f.write("zz-good.dat", "good line\n");

        // Ensure git itself is reachable via absolute program path when PATH is empty.
        let git_bin = if path_value.is_empty() {
            let out = std::process::Command::new("sh")
                .args(["-c", "command -v git"])
                .output()
                .unwrap();
            assert!(out.status.success());
            Some(std::path::PathBuf::from(
                String::from_utf8(out.stdout).unwrap().trim(),
            ))
        } else {
            None
        };
        let git = git_with_env(&f, git_bin, &[("PATH", OsString::from(path_value))]);
        assert_good_and_bad_diff(&git, &f, DiffScope::Uncommitted, None, label).await;
    }

    // Absolute PATH entry containing the filter.
    {
        let f = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f.path());
        let abs_dir = f.path().join("hooks/abs-bin");
        executable(&abs_dir.join("mixedfilter"), MIXED_STDIN_FILTER);
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "mixedfilter"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);
        f.write("bad.dat", "FAIL\n");
        f.write("zz-good.dat", "good line\n");
        let path_value = format!("{}:/usr/bin:/bin", abs_dir.display());
        let git = git_with_env(&f, None, &[("PATH", OsString::from(path_value))]);
        assert_good_and_bad_diff(&git, &f, DiffScope::Uncommitted, None, "absolute").await;
    }
}

#[tokio::test]
async fn missing_filter_finds_executable_available_only_via_git_exec_path() {
    // 1. Absolute temporary GIT_EXEC_PATH outside the worktree and absent from PATH.
    {
        let f = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f.path());
        let exec_dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        executable(&exec_dir.path().join("mixedfilter"), MIXED_STDIN_FILTER);
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "mixedfilter"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);
        f.write("bad.dat", "FAIL\n");
        f.write("zz-good.dat", "good line\n");

        let git = git_with_env(
            &f,
            None,
            &[
                ("PATH", OsString::from("/usr/bin:/bin")),
                ("GIT_EXEC_PATH", exec_dir.path().as_os_str().to_os_string()),
            ],
        );
        assert_good_and_bad_diff(&git, &f, DiffScope::Uncommitted, None, "abs-git-exec-path").await;
    }

    // 2. Relative GIT_EXEC_PATH resolved against wt (not daemon cwd).
    {
        let f = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f.path());
        executable(&f.path().join("hooks/exec/mixedfilter"), MIXED_STDIN_FILTER);
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "mixedfilter"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);
        f.write("bad.dat", "FAIL\n");
        f.write("zz-good.dat", "good line\n");

        let git = git_with_env(
            &f,
            None,
            &[
                ("PATH", OsString::from("/usr/bin:/bin")),
                ("GIT_EXEC_PATH", OsString::from("hooks/exec")),
            ],
        );
        assert_good_and_bad_diff(&git, &f, DiffScope::Uncommitted, None, "rel-git-exec-path").await;
    }
}

#[tokio::test]
async fn missing_filter_treats_tilde_and_percent_f_commands_as_uncertain() {
    // 1. Tilde expansion with %f (`~/bin/mixedfilter %f`) using isolated fake HOME.
    {
        let f = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f.path());
        executable(
            &f.path().join("home/bin/mixedfilter"),
            "#!/bin/sh\ncase \"$1\" in bad*) exit 1 ;; *) cat ;; esac\n",
        );
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "~/bin/mixedfilter %f"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);
        f.write("bad.dat", "FAIL\n");
        f.write("zz-good.dat", "good line\n");
        assert_good_and_bad_diff(&f.git, &f, DiffScope::Uncommitted, None, "tilde-with-arg").await;
    }

    // 2. Single-token tilde expansion (`~/bin/mixedfilter`) without arguments.
    {
        let f = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f.path());
        executable(&f.path().join("home/bin/mixedfilter"), MIXED_STDIN_FILTER);
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "~/bin/mixedfilter"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);
        f.write("bad.dat", "FAIL\n");
        f.write("zz-good.dat", "good line\n");
        assert_good_and_bad_diff(
            &f.git,
            &f,
            DiffScope::Uncommitted,
            None,
            "tilde-single-token",
        )
        .await;
    }

    // 3. Filename-dependent executable selection (`./hooks/bin/%f`).
    {
        let f = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f.path());
        executable(&f.path().join("hooks/bin/bad.dat"), "#!/bin/sh\nexit 1\n");
        executable(&f.path().join("hooks/bin/zz-good.dat"), "#!/bin/sh\ncat\n");
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "./hooks/bin/%f"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);
        f.write("bad.dat", "FAIL\n");
        f.write("zz-good.dat", "good line\n");
        assert_good_and_bad_diff(&f.git, &f, DiffScope::Uncommitted, None, "percent-f-exec").await;
    }
}

#[tokio::test]
async fn missing_filter_preserves_process_precedence_over_clean() {
    // Minimal Git pkt-line v2 process filter in POSIX sh: rejects `bad.dat`
    // and passes `zz-good.dat` through, while `filter.mixed.clean` points to a
    // genuinely missing command. Because `process` takes precedence over `clean`,
    // Atrium must NOT skip the group as missing.
    let proc_filter = "#!/bin/sh\n\
read_pkt() {\n\
    hdr=$(dd bs=4 count=1 2>/dev/null)\n\
    [ ${#hdr} -eq 4 ] || return 1\n\
    len=$(printf '%d' \"0x$hdr\" 2>/dev/null) || return 1\n\
    [ \"$len\" -eq 0 ] && { PKT=\"\"; return 0; }\n\
    body_len=$((len - 4))\n\
    if [ \"$body_len\" -gt 0 ]; then\n\
        PKT=$(dd bs=\"$body_len\" count=1 2>/dev/null)\n\
    else\n\
        PKT=\"\"\n\
    fi\n\
    return 0\n\
}\n\
send_pkt() {\n\
    n=$(( ${#1} + 4 ))\n\
    printf '%04x%s' \"$n\" \"$1\"\n\
}\n\
# Handshake: read client header + version + flush\n\
while read_pkt; do [ -z \"$PKT\" ] && break; done\n\
send_pkt \"git-filter-server\n\"\n\
send_pkt \"version=2\n\"\n\
printf '0000'\n\
# Capabilities\n\
while read_pkt; do [ -z \"$PKT\" ] && break; done\n\
send_pkt \"capability=clean\n\"\n\
printf '0000'\n\
# Request loop\n\
while read_pkt; do\n\
    [ -z \"$PKT\" ] && continue\n\
    path=\"\"\n\
    while :; do\n\
        case \"$PKT\" in pathname=*) path=${PKT#pathname=} ;; esac\n\
        read_pkt || exit 0\n\
        [ -z \"$PKT\" ] && break\n\
    done\n\
    content=\"\"\n\
    while read_pkt; do\n\
        [ -z \"$PKT\" ] && break\n\
        content=\"${content}${PKT}\"\n\
    done\n\
    case \"$path\" in\n\
        bad*)\n\
            send_pkt \"status=error\n\"\n\
            printf '0000'\n\
            ;;\n\
        *)\n\
            send_pkt \"status=success\n\"\n\
            printf '0000'\n\
            if [ -n \"$content\" ]; then send_pkt \"$content\n\"; fi\n\
            printf '0000'\n\
            printf '0000'\n\
            ;;\n\
    esac\n\
done\n";

    let f = Fixture::new();
    executable(&f.path().join("hooks/proc-filter"), proc_filter);
    f.write(".gitattributes", "*.dat filter=mixed\n");
    f.cmd(&["config", "filter.mixed.process", "./hooks/proc-filter"]);
    f.cmd(&[
        "config",
        "filter.mixed.clean",
        "definitely-missing-clean-atrium",
    ]);
    f.cmd(&["config", "filter.mixed.required", "true"]);
    f.write("bad.dat", "FAIL\n");
    f.write("zz-good.dat", "good line\n");
    assert_good_and_bad_diff(
        &f.git,
        &f,
        DiffScope::Uncommitted,
        None,
        "process-over-clean",
    )
    .await;

    // Conversely, a truly missing literal `process` filter skips its group in
    // bounded processes even if `clean` exists.
    let f2 = Fixture::new();
    executable(&f2.path().join("hooks/working-clean"), MIXED_STDIN_FILTER);
    f2.write(".gitattributes", "bad* filter=brokenproc\n");
    f2.cmd(&[
        "config",
        "filter.brokenproc.process",
        "definitely-missing-proc-atrium",
    ]);
    f2.cmd(&["config", "filter.brokenproc.clean", "./hooks/working-clean"]);
    f2.cmd(&["config", "filter.brokenproc.required", "true"]);
    for n in 0..80 {
        f2.write(format!("bad{n:03}.dat"), "x\n");
    }
    f2.write("good.txt", "good line\n");
    let before = f2.processes();
    let summary = f2.summary().await;
    let count = f2.processes() - before;
    assert!(
        count < 30,
        "expected bounded skip for missing process filter: {count}"
    );
    let good = summary
        .files
        .iter()
        .find(|file| file.path == "good.txt")
        .unwrap();
    assert_eq!((good.additions, good.deletions), (1, 0));
    assert_eq!(
        changed_lines(&f2.diff("good.txt").await.unwrap()),
        (vec!["good line".to_owned()], vec![])
    );

    // A config-query error (non-1 exit on `filter.<name>.process`) must be
    // treated as uncertainty rather than falling through to a missing `.clean`.
    {
        let f3 = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f3.path());
        executable(&f3.path().join("hooks/bin/mixedfilter"), MIXED_STDIN_FILTER);
        f3.write(".gitattributes", "*.dat filter=mixed\n");
        f3.cmd(&["config", "filter.mixed.clean", "mixedfilter"]);
        f3.cmd(&["config", "filter.mixed.required", "true"]);
        f3.write("bad.dat", "FAIL\n");
        f3.write("zz-good.dat", "good line\n");
        // Wrapper makes `config --get filter.mixed.process` exit 2 (config error),
        // and `config --get filter.mixed.clean` pretend to be a missing literal
        // command if queried. Proper uncertainty must prevent falling through.
        let wrapper = f3.path().join("hooks/git-config-err");
        executable(
            &wrapper,
            "#!/bin/sh\n\
             case \"$*\" in\n\
                 *'config --get filter.mixed.process'*) exit 2 ;;\n\
                 *'config --get filter.mixed.clean'*) printf 'definitely-missing-if-fell-through\\n'; exit 0 ;;\n\
             esac\n\
             exec git \"$@\"\n",
        );
        let git = git_with_env(
            &f3,
            Some(wrapper),
            &[("PATH", OsString::from("hooks/bin:/usr/bin:/bin"))],
        );
        assert_good_and_bad_diff(
            &git,
            &f3,
            DiffScope::Uncommitted,
            None,
            "config-query-error",
        )
        .await;
    }
}

#[tokio::test]
async fn truly_missing_relative_literal_filter_skips_in_bounded_processes() {
    let f = Fixture::new();
    f.write(".gitattributes", "bad* filter=missing\n");
    f.cmd(&["config", "filter.missing.clean", "./hooks/no-such-filter"]);
    f.cmd(&["config", "filter.missing.required", "true"]);
    for n in 0..120 {
        f.write(format!("bad{n:03}.dat"), "x\n");
    }
    f.write("good.txt", "good line\n");

    let before = f.processes();
    let summary = f.summary().await;
    let count = f.processes() - before;
    assert!(count < 30, "expected bounded process count: {count}");
    let good = summary
        .files
        .iter()
        .find(|file| file.path == "good.txt")
        .unwrap();
    assert_eq!((good.additions, good.deletions), (1, 0));
    assert_eq!(
        changed_lines(&f.diff("good.txt").await.unwrap()),
        (vec!["good line".to_owned()], vec![])
    );
    let bad = summary
        .files
        .iter()
        .find(|file| file.path == "bad000.dat")
        .unwrap();
    assert_eq!((bad.additions, bad.deletions), (0, 0));
    assert!(f.diff("bad000.dat").await.unwrap().hunks.is_empty());
}

#[tokio::test]
async fn relative_path_mixed_filter_past_sixteen_failures_and_budget_exhaustion() {
    // 1. 24 failures + 1 good file with relative PATH succeeds with real diff.
    {
        let f = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f.path());
        executable(&f.path().join("hooks/bin/mixedfilter"), MIXED_STDIN_FILTER);
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "mixedfilter"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);
        for n in 0..24 {
            f.write(format!("bad{n:02}.dat"), "FAIL\n");
        }
        f.write("zz-good.dat", "good line\n");
        let git = git_with_env(
            &f,
            None,
            &[("PATH", OsString::from("hooks/bin:/usr/bin:/bin"))],
        );
        let summary = git
            .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
            .await
            .unwrap();
        let good = summary
            .files
            .iter()
            .find(|file| file.path == "zz-good.dat")
            .unwrap();
        assert_eq!((good.additions, good.deletions), (1, 0));
        let diff = git
            .file_diff(
                &f.ctx,
                f.path(),
                DiffScope::Uncommitted,
                None,
                &Fixture::id("zz-good.dat"),
                DiffContext::Lines { n: 3 },
            )
            .await
            .unwrap();
        assert!(!diff.truncated);
        assert_eq!(changed_lines(&diff), (vec!["good line".to_owned()], vec![]));
    }

    // 2. 80 failures + 1 good file exhausts budget and returns explicit error.
    {
        let f = Fixture::new();
        assert_ne!(std::env::current_dir().unwrap(), f.path());
        executable(&f.path().join("hooks/bin/mixedfilter"), MIXED_STDIN_FILTER);
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "mixedfilter"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);
        for n in 0..80 {
            f.write(format!("bad{n:03}.dat"), "FAIL\n");
        }
        f.write("zz-good.dat", "good line\n");
        let git = git_with_env(
            &f,
            None,
            &[("PATH", OsString::from("hooks/bin:/usr/bin:/bin"))],
        );
        let before = f.processes();
        let result = git
            .diff_summary(&f.ctx, f.path(), DiffScope::Uncommitted, None)
            .await;
        let count = f.processes() - before;
        assert!(count < 95, "process count must stay bounded: {count}");
        assert!(
            matches!(result, Err(GitError::Precondition(_))),
            "budget exhaustion must error, not return empty diff: {result:?}"
        );
    }
}

#[tokio::test]
async fn relative_path_filter_covers_both_scopes_real_index_deadline_and_cancel() {
    let f = Fixture::new();
    assert_ne!(std::env::current_dir().unwrap(), f.path());
    let base = f.cmd(&["rev-parse", "HEAD"]);

    executable(&f.path().join("hooks/bin/mixedfilter"), MIXED_STDIN_FILTER);
    f.write(".gitattributes", "*.dat filter=mixed\n");
    f.cmd(&["config", "filter.mixed.clean", "mixedfilter"]);
    f.cmd(&["config", "filter.mixed.required", "true"]);
    f.write("committed.dat", "committed line\n");
    f.cmd(&["add", ".gitattributes"]);
    // Stage and commit committed.dat with PATH including hooks/bin.
    for argv in [
        &["add", "committed.dat"][..],
        &["commit", "-qm", "add committed.dat"][..],
    ] {
        let status = std::process::Command::new("git")
            .current_dir(f.path())
            .args(argv)
            .envs(f.base_env())
            .env("PATH", "hooks/bin:/usr/bin:/bin")
            .status()
            .unwrap();
        assert!(status.success(), "{argv:?}");
    }

    // Working-tree changes + a real staged file whose index entry must stay intact.
    f.write("staged.txt", "staged line\n");
    let status = std::process::Command::new("git")
        .current_dir(f.path())
        .args(["add", "staged.txt"])
        .envs(f.base_env())
        .env("PATH", "hooks/bin:/usr/bin:/bin")
        .status()
        .unwrap();
    assert!(status.success());
    f.write("bad.dat", "FAIL\n");
    f.write("zz-good.dat", "good line\n");

    let git = git_with_env(
        &f,
        None,
        &[("PATH", OsString::from("hooks/bin:/usr/bin:/bin"))],
    );
    assert_good_and_bad_diff(&git, &f, DiffScope::Uncommitted, None, "scope-uncommitted").await;
    assert_good_and_bad_diff(
        &git,
        &f,
        DiffScope::SinceBase,
        Some(&base),
        "scope-since-base",
    )
    .await;

    // Also verify committed.dat appears with real hunk in SinceBase.
    let committed_diff = git
        .file_diff(
            &f.ctx,
            f.path(),
            DiffScope::SinceBase,
            Some(&base),
            &Fixture::id("committed.dat"),
            DiffContext::Lines { n: 3 },
        )
        .await
        .unwrap();
    assert!(!committed_diff.truncated);
    assert_eq!(
        changed_lines(&committed_diff),
        (vec!["committed line".to_owned()], vec![])
    );

    // Deadline honored during filter execution.
    {
        let (f_dead, git, marker) = endless_filter();
        let trying = Instant::now();
        let mut patience = Duration::from_millis(250);
        loop {
            let _ = std::fs::remove_file(&marker);
            let started = Instant::now();
            let mut ctx = f_dead.ctx.clone();
            ctx.deadline = started + patience;
            let op = git.diff_summary(&ctx, f_dead.path(), DiffScope::Uncommitted, None);
            // The filter never ends, and nothing else ends the command if no
            // deadline is honored at all.
            let res = tokio::time::timeout(TRYING, op)
                .await
                .expect("a diff past its deadline never answered");
            let took = started.elapsed();
            assert!(
                matches!(res, Err(GitError::Timeout { .. } | GitError::Deadline)),
                "expected timeout/deadline, got {res:?}"
            );
            let filtering = marker.exists();
            if filtering && took < COMMAND_DEADLINE.min(patience + STOP_GRACE) {
                break;
            }
            assert!(
                trying.elapsed() < TRYING,
                "with a deadline of {patience:?} the answer took {took:?} \
                 (filter started: {filtering})"
            );
            if !filtering {
                patience = (patience * 2).min(COMMAND_DEADLINE / 2);
            }
        }
    }

    // Cancellation honored during filter execution.
    {
        let (f_cancel, git, marker) = endless_filter();
        let trying = Instant::now();
        loop {
            let _ = std::fs::remove_file(&marker);
            let started = Instant::now();
            let mut ctx = f_cancel.ctx.clone();
            ctx.cancel = Default::default();
            ctx.deadline = started + TRYING;
            let cancel = ctx.cancel.clone();
            let op = git.diff_summary(&ctx, f_cancel.path(), DiffScope::Uncommitted, None);
            tokio::pin!(op);
            let mut cancelled = started;
            let res = tokio::select! {
                res = &mut op => res,
                () = wait_for(&marker) => {
                    cancelled = Instant::now();
                    cancel.cancel();
                    op.await
                }
            };
            let took = started.elapsed();
            if took < COMMAND_DEADLINE && cancelled.elapsed() < STOP_GRACE {
                assert!(
                    matches!(res, Err(GitError::Cancelled { .. })),
                    "expected Cancelled, got {res:?}"
                );
                break;
            }
            assert!(
                trying.elapsed() < TRYING,
                "a cancelled diff answered after {took:?}: {res:?}"
            );
        }
    }
}

/// How long a test tries again on a busy machine.
///
/// The filter of [`endless_filter`] never ends, so what ends a command is the
/// deadline or the cancel under test, or else the product's own limit for one
/// command (`COMMAND_DEADLINE`, 8 s). An answer before that limit shows that
/// it was not the limit; one after it shows nothing, on a slow machine. If the
/// deadline or the cancel is not honored, every answer comes after it. In the
/// same way, every answer takes [`STOP_GRACE`] if the filter isn't told to stop.
const TRYING: Duration = Duration::from_secs(120);

/// How long the product waits for a git command that it told to stop
/// (`GIT_STOP_GRACE` in `src/runner.rs`), before it kills it.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// A changed file whose clean filter leaves the marker (the path returned)
/// once it runs, and goes on while the marker is there: so it ends with the
/// fixture, if nothing else ended it.
fn endless_filter() -> (Fixture, Git, std::path::PathBuf) {
    let f = Fixture::new();
    let marker = f.path().join("hooks/filter-started");
    executable(
        &f.path().join("hooks/bin/slowfilter"),
        format!(
            "#!/bin/sh\n: > \"{0}\"\nwhile [ -e \"{0}\" ]; do sleep 0.05; done\n",
            marker.display()
        ),
    );
    f.write(".gitattributes", "*.dat filter=slow\n");
    f.cmd(&["config", "filter.slow.clean", "slowfilter"]);
    f.cmd(&["config", "filter.slow.required", "true"]);
    f.write("a.dat", "hello\n");
    let git = git_with_env(
        &f,
        None,
        &[("PATH", OsString::from("hooks/bin:/usr/bin:/bin"))],
    );
    (f, git, marker)
}
