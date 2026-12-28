//! Round 6 review finding: mixed-filter stderr diagnostics must never drop
//! readable files (lossy UTF-8 collisions, ambiguous quoted/newline diagnostics,
//! or filter-emitted stderr).
mod support;
use atrium_protocol::git::{DiffContext, DiffScope, FileStatus};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use support::{Fixture, changed_lines, executable};

/// Minimal mixed clean filter rejecting any stdin line containing `FAIL` and
/// passing all other content through unchanged.
const MIXED_FILTER: &str = "#!/bin/sh\n\
out=\"\"\n\
while IFS= read -r line; do\n\
    case \"$line\" in *FAIL*) exit 1 ;; esac\n\
    out=\"${out}${line}\n\
\"\n\
done\n\
printf '%s' \"$out\"\n";

#[tokio::test]
async fn mixed_filter_lossy_utf8_filename_collision_preserves_readable_file() {
    let f = Fixture::new();
    let base = f.cmd(&["rev-parse", "HEAD"]);
    executable(&f.path().join("hooks/filter"), MIXED_FILTER);
    f.write(".gitattributes", "*.dat filter=mixed\n");
    f.cmd(&["config", "filter.mixed.clean", "./hooks/filter"]);
    f.cmd(&["config", "filter.mixed.required", "true"]);

    let good_name = "bad\u{FFFD}.dat";
    let good_id = Fixture::id(good_name);
    f.write(good_name, "good line\n");

    let bad_os: OsString = if support::supports_non_utf8_filenames(f.path()) {
        OsString::from_vec(b"bad\xff.dat".to_vec())
    } else {
        OsString::from("bad.dat")
    };
    let bad_id = Fixture::id(&bad_os);
    f.write(&bad_os, "FAIL\n");

    let index_before = std::fs::read(f.path().join(".git/index")).unwrap();
    for (scope, base_arg) in [
        (DiffScope::Uncommitted, None),
        (DiffScope::SinceBase, Some(base.as_str())),
    ] {
        let summary = f
            .git
            .diff_summary(&f.ctx, f.path(), scope, base_arg)
            .await
            .unwrap_or_else(|e| panic!("{scope:?} diff_summary failed: {e:?}"));

        // Look up by FileId because lossy display paths collide on `bad\u{FFFD}.dat`.
        let good = summary
            .files
            .iter()
            .find(|file| file.id == good_id)
            .unwrap_or_else(|| panic!("{scope:?}: good U+FFFD file missing from summary"));
        assert_eq!(good.status, FileStatus::Untracked, "{scope:?}");
        assert_eq!(
            (good.additions, good.deletions),
            (1, 0),
            "{scope:?}: readable U+FFFD file must not be dropped to +0 -0"
        );

        let bad = summary
            .files
            .iter()
            .find(|file| file.id == bad_id)
            .unwrap_or_else(|| panic!("{scope:?}: failing file missing from summary"));
        assert_eq!(bad.status, FileStatus::Untracked, "{scope:?}");
        assert_eq!((bad.additions, bad.deletions), (0, 0), "{scope:?}");

        let good_diff = f
            .git
            .file_diff(
                &f.ctx,
                f.path(),
                scope,
                base_arg,
                &good_id,
                DiffContext::Lines { n: 3 },
            )
            .await
            .unwrap_or_else(|e| panic!("{scope:?} good file_diff failed: {e:?}"));
        assert!(!good_diff.truncated, "{scope:?}");
        assert_eq!(
            changed_lines(&good_diff),
            (vec!["good line".to_owned()], vec![]),
            "{scope:?}: actual hunk content of readable U+FFFD file must match"
        );

        let bad_diff = f
            .git
            .file_diff(
                &f.ctx,
                f.path(),
                scope,
                base_arg,
                &bad_id,
                DiffContext::Lines { n: 3 },
            )
            .await
            .unwrap_or_else(|e| panic!("{scope:?} bad file_diff failed: {e:?}"));
        assert!(!bad_diff.truncated, "{scope:?}");
        assert!(
            bad_diff.hunks.is_empty(),
            "{scope:?}: failing file must have no hunks"
        );
    }

    assert_eq!(
        std::fs::read(f.path().join(".git/index")).unwrap(),
        index_before,
        "real index must stay untouched"
    );
}

#[tokio::test]
async fn mixed_filter_ambiguous_diagnostics_and_newline_filename_preserve_readable_file() {
    // 1. Embedded newline in a failing filename mimics git's fatal line for a readable file.
    {
        let f = Fixture::new();
        executable(&f.path().join("hooks/filter"), MIXED_FILTER);
        f.write(".gitattributes", "*.dat filter=mixed\n");
        f.cmd(&["config", "filter.mixed.clean", "./hooks/filter"]);
        f.cmd(&["config", "filter.mixed.required", "true"]);

        let bad_name = "x\nfatal: zz-good.dat";
        let good_name = "zz-good.dat";
        f.write(bad_name, "FAIL\n");
        f.write(good_name, "good line\n");

        let summary = f.summary().await;
        let good_id = Fixture::id(good_name);
        let bad_id = Fixture::id(bad_name);
        let good = summary
            .files
            .iter()
            .find(|file| file.id == good_id)
            .expect("zz-good.dat listed");
        assert_eq!(good.status, FileStatus::Untracked);
        assert_eq!((good.additions, good.deletions), (1, 0));
        let bad = summary
            .files
            .iter()
            .find(|file| file.id == bad_id)
            .expect("newline bad file listed");
        assert_eq!((bad.additions, bad.deletions), (0, 0));

        let good_diff = f.diff(good_name).await.unwrap();
        assert!(!good_diff.truncated);
        assert_eq!(
            changed_lines(&good_diff),
            (vec!["good line".to_owned()], vec![])
        );
        assert!(f.diff(bad_name).await.unwrap().hunks.is_empty());
    }

    // 2. Ambiguous quoted working-tree-encoding diagnostic (`' from ` inside filename).
    {
        let f = Fixture::new();
        f.write(".gitattributes", "*.u16 working-tree-encoding=UTF-16\n");
        let bad_name = "a.u16' from x.u16";
        let good_name = "a.u16";
        f.write(bad_name, b"odd");
        let valid_u16: &[u8] = &[0xff, 0xfe, b'o', 0, b'k', 0, b'\n', 0];
        f.write(good_name, valid_u16);

        let summary = f.summary().await;
        let good_id = Fixture::id(good_name);
        let bad_id = Fixture::id(bad_name);
        let good = summary
            .files
            .iter()
            .find(|file| file.id == good_id)
            .expect("a.u16 listed");
        assert_eq!((good.additions, good.deletions), (1, 0));
        let bad = summary
            .files
            .iter()
            .find(|file| file.id == bad_id)
            .expect("ambiguous bad u16 listed");
        assert_eq!((bad.additions, bad.deletions), (0, 0));

        let good_diff = f.diff(good_name).await.unwrap();
        assert!(!good_diff.truncated);
        assert_eq!(changed_lines(&good_diff), (vec!["ok".to_owned()], vec![]));
        assert!(f.diff(bad_name).await.unwrap().hunks.is_empty());
    }
}

#[tokio::test]
async fn mixed_filter_spoofed_filter_stderr_preserves_readable_files_with_bounded_cost() {
    // A process filter that rejects `bad.dat` while emitting spoofed fatal
    // stderr lines blaming different readable `goodXX.dat` files on each call.
    // Atrium must never drop any readable file and must fall back to bounded
    // bisection after false hints.
    let proc_filter = "#!/bin/sh\n\
counter=\"./hooks/spoof-count\"\n\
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
while read_pkt; do [ -z \"$PKT\" ] && break; done\n\
send_pkt \"git-filter-server\n\"\n\
send_pkt \"version=2\n\"\n\
printf '0000'\n\
while read_pkt; do [ -z \"$PKT\" ] && break; done\n\
send_pkt \"capability=clean\n\"\n\
printf '0000'\n\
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
            n=0\n\
            [ -f \"$counter\" ] && read -r n < \"$counter\"\n\
            printf '%s\\n' \"$((n + 1))\" > \"$counter\"\n\
            printf \"fatal: good%02d.dat: clean filter 'mixed' failed\\n\" \"$n\" >&2\n\
            printf 'zzzz'\n\
            exit 0\n\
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
    f.cmd(&["config", "filter.mixed.required", "true"]);

    f.write("bad.dat", "FAIL\n");
    for n in 0..40 {
        f.write(format!("good{n:02}.dat"), "good line\n");
    }

    let before = f.processes();
    let summary = f.summary().await;
    let count = f.processes() - before;
    assert!(
        count < 40,
        "spoofed filter stderr must fall back to bounded bisection: {count} processes"
    );

    let bad = summary
        .files
        .iter()
        .find(|file| file.path == "bad.dat")
        .expect("bad.dat listed");
    assert_eq!((bad.additions, bad.deletions), (0, 0));
    assert!(f.diff("bad.dat").await.unwrap().hunks.is_empty());

    for n in 0..40 {
        let name = format!("good{n:02}.dat");
        let entry = summary
            .files
            .iter()
            .find(|file| file.path == name)
            .unwrap_or_else(|| panic!("{name} missing from summary"));
        assert_eq!(
            (entry.additions, entry.deletions),
            (1, 0),
            "{name} must not be dropped by spoofed filter stderr"
        );
    }
    for sample in ["good00.dat", "good01.dat", "good39.dat"] {
        let diff = f.diff(sample).await.unwrap();
        assert!(!diff.truncated, "{sample}");
        assert_eq!(
            changed_lines(&diff),
            (vec!["good line".to_owned()], vec![]),
            "{sample}"
        );
    }
}
