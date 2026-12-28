//! Ordinary repositories: names × changes × content, and the user's settings.
//!
//! Git itself says what is right, through commands the crate doesn't use: the
//! test stages everything in an index of its own, and compares the blobs. A
//! patch is right if it turns the old blob into the new one, so no second patch
//! parser is needed here. `%` in a name or a content stands for the number of
//! its group, so nothing is alike by accident.
mod support;
use atrium_protocol::git::{
    CommitRequest, DiffContext, DiffFile, DiffScope, FileDiff, FileId, FileStatus, LineKind,
    MergeMode,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
};
use support::{Fixture, MARK, executable, owned};

const NAMES: &[&[u8]] = &[
    b"plain%",
    b"two words%",
    b" lead%",
    b"%trail ",
    b"tab\t%",
    b"line\n%",
    b"quote\"%",
    b"back\\slash%",
    b"\\%",
    "ação%".as_bytes(),
    #[cfg(not(target_os = "macos"))]
    b"caf\xe9%",
    b"-dash%",
    b"--all%",
    b"%*",
    b"?[%a-z]{x,y}",
    b":(top)%",
    b"!%#",
    b"b/%",
];

const CONTENTS: usize = 9;
/// The content before and after a change.
fn content(kind: usize, group: usize) -> (Vec<u8>, Vec<u8>) {
    let body: Vec<String> = (1..=12).map(|n| format!("line {n} of %\n")).collect();
    let (head, tail) = (body[..6].concat(), body[6..].concat());
    let like_a_patch = [
        "-- x %\n",
        "++ x %\n",
        "@@ -1 +1 @@\n",
        "diff --git a/% b/%\n",
        "--- a/%\n",
        "+++ b/%\n",
        "\\ No newline at end of file\n",
        "-\n",
        "\n",
        " \n",
        "+\n",
    ];
    let mut reversed = like_a_patch;
    reversed.reverse();
    let text = |parts: &[&str]| parts.concat().into_bytes();
    let (old, new) = match kind {
        0 => (
            text(&[&head, &tail]),
            text(&[&head, "\nnew %\n", &body[8..].concat()]),
        ),
        1 => (
            text(&[&head, &like_a_patch.concat(), &tail]),
            text(&[&head, &reversed.concat(), &tail, &like_a_patch.concat()]),
        ),
        2 => (
            text(&[&head, &tail, "last %"]),
            text(&[&head, &tail, "end %"]),
        ),
        3 => (
            text(&[&head, &tail, "last %\n"]),
            text(&[&head, &tail, "last %"]),
        ),
        4 => (
            text(&[&head, &tail]).replace_bytes(b"\n", b"\r\n"),
            text(&[&head, "new %\n", &tail]).replace_bytes(b"\n", b"\r\n"),
        ),
        5 => (text(&[&head, &tail]), vec![]),
        6 => (vec![], text(&[&head, &tail])),
        7 => (
            [b"\0\x01\n%", head.as_bytes()].concat(),
            [b"\0\x02\n%", head.as_bytes()].concat(),
        ),
        _ => (
            [head.as_bytes(), b"caf\xe9 %\n"].concat(),
            [head.as_bytes(), b"caf\xe9s %\n"].concat(),
        ),
    };
    (number(&old, group), number(&new, group))
}
trait ReplaceBytes {
    fn replace_bytes(&self, from: &[u8], to: &[u8]) -> Vec<u8>;
}
impl ReplaceBytes for Vec<u8> {
    fn replace_bytes(&self, from: &[u8], to: &[u8]) -> Vec<u8> {
        let byte = from[0];
        let parts: Vec<_> = self.split(|b| *b == byte).collect();
        parts.join(to)
    }
}
fn number(text: &[u8], group: usize) -> Vec<u8> {
    text.to_vec()
        .replace_bytes(b"%", group.to_string().as_bytes())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Modified,
    New,
    Deleted,
    Renamed,
    FileToLink,
    LinkToFile,
    FileToFolder,
    FolderToFile,
    /// The link leads to a folder that has a file of the same name.
    FolderToLink,
    LinkToFolder,
    Mode,
}
const CHANGES: [Change; 11] = [
    Change::Modified,
    Change::New,
    Change::Deleted,
    Change::Renamed,
    Change::FileToLink,
    Change::LinkToFile,
    Change::FileToFolder,
    Change::FolderToFile,
    Change::FolderToLink,
    Change::LinkToFolder,
    Change::Mode,
];

/// A group is what one commit has to contain as a whole.
struct Group {
    number: usize,
    name: Vec<u8>,
    content: usize,
    change: Change,
    /// Whether its patches are read, which costs the most by far. A third of
    /// them, another one for each change, has every pair of the three.
    opened: bool,
}
impl Group {
    fn path(&self, f: &Fixture) -> PathBuf {
        f.path().join(OsStr::from_bytes(&self.name))
    }
    fn moved(&self) -> Vec<u8> {
        [&self.name, &b".moved"[..]].concat()
    }
    fn before(&self, f: &Fixture) {
        use Change::*;
        let path = self.path(f);
        let (old, _) = content(self.content, self.number);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        match self.change {
            New => (),
            Modified | Deleted | Renamed | FileToLink | FileToFolder | Mode => {
                std::fs::write(path, old).unwrap()
            }
            LinkToFile => symlink(format!("nowhere {}", self.number), path).unwrap(),
            LinkToFolder => symlink("elsewhere", path).unwrap(),
            FolderToFile | FolderToLink => {
                std::fs::create_dir(&path).unwrap();
                std::fs::write(path.join("in side"), old).unwrap();
                std::fs::write(path.join("-b"), number(b"second %\n", self.number)).unwrap();
            }
        }
    }
    fn after(&self, f: &Fixture) {
        use Change::*;
        let path = self.path(f);
        let (_, new) = content(self.content, self.number);
        match self.change {
            Modified | New => std::fs::write(path, new).unwrap(),
            Deleted => std::fs::remove_file(path).unwrap(),
            Renamed => {
                std::fs::remove_file(path).unwrap();
                let moved = OsString::from_vec(self.moved());
                std::fs::write(f.path().join(moved), new).unwrap();
            }
            FileToLink => {
                std::fs::remove_file(&path).unwrap();
                symlink(format!("nowhere {}", self.number), path).unwrap();
            }
            LinkToFile => {
                std::fs::remove_file(&path).unwrap();
                std::fs::write(path, new).unwrap();
            }
            FileToFolder | LinkToFolder => {
                std::fs::remove_file(&path).unwrap();
                std::fs::create_dir(&path).unwrap();
                std::fs::write(path.join("in side"), new).unwrap();
                std::fs::write(path.join("-b"), number(b"second %\n", self.number)).unwrap();
            }
            FolderToFile => {
                std::fs::remove_dir_all(&path).unwrap();
                std::fs::write(path, new).unwrap();
            }
            FolderToLink => {
                std::fs::remove_dir_all(&path).unwrap();
                symlink("elsewhere", path).unwrap();
            }
            Mode => {
                let mode = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(path, mode).unwrap();
            }
        }
    }
    fn owns(&self, path: &[u8]) -> bool {
        let below = |name: &[u8]| {
            path.strip_prefix(name)
                .is_some_and(|rest| rest.is_empty() || rest[0] == b'/')
        };
        below(&self.name) || below(&self.moved())
    }
}

/// Git's bytes, without any setting of this machine.
fn git(f: &Fixture, argv: &[&str], input: &[u8], index: Option<&Path>) -> Vec<u8> {
    let file = f.path().join("hooks/stdin");
    std::fs::write(&file, input).unwrap();
    let mut command = std::process::Command::new("git");
    command
        .current_dir(f.path())
        .args(argv)
        .envs(f.base_env())
        .stdin(std::fs::File::open(file).unwrap());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let out = command.output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{argv:?}: {stderr}");
    out.stdout
}
fn fields(bytes: &[u8]) -> Vec<&[u8]> {
    let mut fields: Vec<_> = bytes.split(|b| *b == 0).collect();
    assert_eq!(fields.pop(), Some(&b""[..]), "a complete listing");
    fields
}

/// `<old mode> <new mode> <old blob> <new blob> <status>`, and the paths.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Record {
    about: Vec<String>,
    old: Option<Vec<u8>>,
    path: Vec<u8>,
}
fn records(listing: &[u8]) -> Vec<Record> {
    let mut fields = fields(listing).into_iter();
    let mut records = Vec::new();
    while let Some(about) = fields.next() {
        let about = String::from_utf8(about.to_vec()).unwrap();
        let about = about.trim_start_matches(':').split(' ');
        let about: Vec<_> = about.map(str::to_owned).collect();
        let old = about[4].starts_with('R').then(|| fields.next().unwrap());
        records.push(Record {
            about,
            old: old.map(<[u8]>::to_vec),
            path: fields.next().unwrap().to_vec(),
        });
    }
    records
}

/// Everything `git add -A` would stage.
struct Truth {
    renames: Vec<Record>,
    plain: Vec<Record>,
    /// Added and removed lines; `None` if binary.
    counts: BTreeMap<Vec<u8>, Option<(u32, u32)>>,
    blobs: BTreeMap<String, Vec<u8>>,
    tracked: BTreeSet<Vec<u8>>,
    tree: Vec<u8>,
}
const RAW: [&str; 8] = [
    "-c",
    "diff.orderFile=/dev/null",
    "diff",
    "--cached",
    "--no-ext-diff",
    "--no-abbrev",
    "--no-relative",
    "-z",
];
fn truth(f: &Fixture) -> Truth {
    let index = f.path().join("hooks/all");
    std::fs::copy(f.path().join(".git/index"), &index).unwrap();
    let all = Some(index.as_path());
    git(f, &["add", "-A"], b"", all);
    let diff = |flags: &[&str]| git(f, &[&RAW, flags, &["HEAD"]].concat(), b"", all);
    let renames = records(&diff(&["--raw", "-M"]));
    let plain = records(&diff(&["--raw", "--no-renames"]));
    let numstat = diff(&["--numstat", "-M"]);
    let mut counts = BTreeMap::new();
    let mut numbers = fields(&numstat).into_iter();
    while let Some(record) = numbers.next() {
        let mut columns = record.splitn(3, |b| *b == b'\t');
        let mut column = || columns.next().unwrap();
        let number = |text: &[u8]| std::str::from_utf8(text).unwrap().parse().ok();
        let (added, removed, path) = (number(column()), number(column()), column());
        let path = if path.is_empty() {
            numbers.next().unwrap();
            numbers.next().unwrap()
        } else {
            path
        };
        counts.insert(path.to_vec(), added.zip(removed));
    }
    let mut blobs = BTreeMap::new();
    for record in &plain {
        for hash in &record.about[2..4] {
            if !hash.bytes().all(|b| b == b'0') {
                blobs.insert(hash.clone(), vec![]);
            }
        }
    }
    let wanted: String = blobs.keys().map(|hash| format!("{hash}\n")).collect();
    let objects = git(f, &["cat-file", "--batch"], wanted.as_bytes(), None);
    let mut rest = objects.as_slice();
    for (hash, blob) in &mut blobs {
        let end = rest.iter().position(|b| *b == b'\n').unwrap();
        let header = std::str::from_utf8(&rest[..end]).unwrap();
        assert!(header.starts_with(hash.as_str()), "{header}");
        let size: usize = header.rsplit(' ').next().unwrap().parse().unwrap();
        *blob = rest[end + 1..][..size].to_vec();
        rest = &rest[end + size + 2..];
    }
    let tracked = git(f, &["ls-files", "-z"], b"", None);
    Truth {
        renames,
        plain,
        counts,
        blobs,
        tracked: fields(&tracked).into_iter().map(<[u8]>::to_vec).collect(),
        tree: git(f, &["write-tree"], b"", all),
    }
}

fn bytes(id: &FileId) -> Vec<u8> {
    let digits = id.0.as_bytes().chunks(2);
    digits
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}
fn show(path: &[u8]) -> String {
    path.escape_ascii().to_string()
}

fn check_summary(files: &[DiffFile], truth: &Truth) {
    let mut expected = BTreeMap::new();
    for record in &truth.renames {
        let status = match record.about[4].as_bytes()[0] {
            b'A' if !truth.tracked.contains(&record.path) => FileStatus::Untracked,
            b'A' => FileStatus::Added,
            b'D' => FileStatus::Deleted,
            b'M' => FileStatus::Modified,
            b'R' => FileStatus::Renamed,
            b'T' => FileStatus::TypeChanged,
            _ => panic!("{record:?}"),
        };
        let counts = truth.counts[&record.path];
        let is = (
            status,
            record.old.clone(),
            counts.unwrap_or_default(),
            counts.is_none(),
            record.about[1] == "120000",
        );
        expected.insert(record.path.clone(), is);
    }
    let mut seen = BTreeMap::new();
    for file in files {
        let path = bytes(&file.id);
        assert_eq!(file.path, String::from_utf8_lossy(&path));
        let is = (
            file.status,
            file.old_id.as_ref().map(bytes),
            (file.additions, file.deletions),
            file.binary,
            file.symlink,
        );
        assert!(seen.insert(path, is).is_none(), "listed twice: {file:?}");
    }
    for (path, is) in &expected {
        assert_eq!(seen.get(path), Some(is), "{}", show(path));
    }
    assert_eq!(seen.len(), expected.len());
}

/// The lines of a blob, and whether the last one ends.
fn lines(blob: &[u8]) -> (Vec<String>, bool) {
    if blob.is_empty() {
        return (vec![], true);
    }
    let complete = blob.ends_with(b"\n");
    let text = blob.strip_suffix(b"\n").unwrap_or(blob);
    let lines = text.split(|b| *b == b'\n');
    let lines = lines.map(|l| String::from_utf8_lossy(l).into_owned());
    (lines.collect(), complete)
}
/// The hunks turn one blob into the other, and hide no difference.
fn check_patch(diff: &FileDiff, record: &Record, truth: &Truth) {
    let label = show(&record.path);
    assert!(!diff.truncated && diff.truncated_lines == 0, "{label}");
    let empty = vec![];
    let blob = |hash: &String| truth.blobs.get(hash).unwrap_or(&empty);
    let (old, new) = (blob(&record.about[2]), blob(&record.about[3]));
    // The old file is removed, and then the new one is created.
    let replaced = record.about[4] == "T";
    let binary = |blob: &Vec<u8>| blob.contains(&0);
    if !replaced && (binary(old) || binary(new)) {
        assert!(diff.hunks.is_empty(), "{label}");
        return;
    }
    let visible = |blob: &Vec<u8>| lines(if binary(blob) { b"" } else { blob });
    let ((old, old_ends), (new, new_ends)) = (visible(old), visible(new));
    let (mut o, mut n) = (0, 0);
    for hunk in &diff.hunks {
        let first = |start: u32, count: u32| (start - u32::from(count > 0)) as usize;
        if !replaced {
            let hidden_old = o..first(hunk.old_start, hunk.old_lines);
            let hidden_new = n..first(hunk.new_start, hunk.new_lines);
            (o, n) = (hidden_old.end, hidden_new.end);
            assert_eq!(old[hidden_old], new[hidden_new], "{label}: hidden");
        }
        assert!(hunk.header.starts_with("@@ -"), "{label}");
        let (from_o, from_n) = (o, n);
        let mut shown = hunk.lines.iter().peekable();
        while let Some(line) = shown.next() {
            assert!(!line.cut, "{label}");
            assert_ne!(line.kind, LineKind::NoNewlineMarker, "{label}: marker");
            let mut unfinished = false;
            let is_old = line.kind != LineKind::Added;
            let is_new = line.kind != LineKind::Removed;
            if is_old {
                assert_eq!(line.text, old[o], "{label}: old line {o}");
                o += 1;
                unfinished |= o == old.len() && !old_ends;
            }
            if is_new {
                assert_eq!(line.text, new[n], "{label}: new line {n}");
                n += 1;
                unfinished |= n == new.len() && !new_ends;
            }
            let numbers = (is_old.then_some(o as u32), is_new.then_some(n as u32));
            assert_eq!((line.old_no, line.new_no), numbers, "{label}");
            let marker = shown.next_if(|l| l.kind == LineKind::NoNewlineMarker);
            assert_eq!(marker.is_some(), unfinished, "{label}: {line:?}");
        }
        let counts = (hunk.old_lines as usize, hunk.new_lines as usize);
        assert_eq!((o - from_o, n - from_n), counts, "{label}");
    }
    assert_eq!(old[o..], new[n..], "{label}: hidden at the end");
    if replaced {
        assert_eq!((o, n), (old.len(), new.len()), "{label}");
    }
}

/// A repository with a change per group: half of them staged.
fn change(f: &Fixture, groups: &[Group], early: &[[&str; 2]], late: &[[&str; 2]]) {
    let configure = |settings: &[[&str; 2]]| {
        for [key, value] in settings {
            f.cmd(&["config", key, value]);
        }
    };
    configure(early);
    std::fs::create_dir(f.path().join("elsewhere")).unwrap();
    f.write("elsewhere/in side", "somebody else's\n");
    f.write("untouched", "untouched\n");
    groups.iter().for_each(|group| group.before(f));
    git(f, &["add", "-A"], b"", None);
    f.cmd(&["-c", "commit.gpgSign=false", "commit", "-qm", "before"]);
    configure(late);
    groups.iter().for_each(|group| group.after(f));
    let mut staged = Vec::new();
    for group in groups.iter().filter(|group| group.number % 4 < 2) {
        staged.extend([b":(literal)", group.name.as_slice(), b"\0"].concat());
        if group.change == Change::Renamed {
            staged.extend([b":(literal)", &group.moved()[..], b"\0"].concat());
        }
    }
    let argv = ["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"];
    git(f, &argv, &staged, None);
}

/// Reads everything, commits every other group, reads what is left, and
/// commits the rest.
async fn check(f: &Fixture, groups: &[Group]) {
    let mut truth = truth(f);
    let summary = f.summary().await;
    assert_eq!(summary.omitted_files, 0);
    check_summary(&summary.files, &truth);
    let owner = |path: &[u8]| {
        let mut owners = groups.iter().filter(|group| group.owns(path));
        let owner = owners.next().unwrap_or_else(|| panic!("{}", show(path)));
        assert!(owners.next().is_none(), "{}", show(path));
        owner
    };
    for (n, record) in truth.renames.iter().enumerate() {
        if !owner(&record.path).opened {
            continue;
        }
        let context = match n % 3 {
            0 => DiffContext::Full,
            1 => DiffContext::Lines { n: 3 },
            _ => DiffContext::Lines { n: 0 },
        };
        let id = Fixture::id(OsStr::from_bytes(&record.path));
        let diff = f
            .git
            .file_diff(&f.ctx, f.path(), DiffScope::Uncommitted, None, &id, context)
            .await
            .unwrap_or_else(|e| panic!("{}: {e:?}", show(&record.path)));
        assert_eq!(diff.id, id);
        check_patch(&diff, record, &truth);
    }

    let message = "Half\n\n# of it";
    // Empty files are alike: git can pair two of different groups, and a rename
    // is one change.
    let mut halves: Vec<_> = groups.iter().map(|group| group.number % 2).collect();
    let pairs = truth.renames.iter().filter_map(|record| {
        let old = owner(record.old.as_ref()?);
        Some((old.number, owner(&record.path).number))
    });
    let pairs: Vec<_> = pairs.collect();
    while let Some((old, new)) = pairs.iter().find(|(old, new)| halves[*old] != halves[*new]) {
        (halves[*old], halves[*new]) = (0, 0);
    }
    for half in [0, 1] {
        let (mine, rest): (Vec<_>, Vec<_>) = truth
            .plain
            .iter()
            .cloned()
            .partition(|record| halves[owner(&record.path).number] == half);
        assert!(!mine.is_empty());
        let index = |f: &Fixture| {
            let listing = git(f, &["ls-files", "--stage", "-z"], b"", None);
            let mut entries: Vec<_> = fields(&listing).into_iter().map(<[u8]>::to_vec).collect();
            let path = |entry: &[u8]| entry.splitn(2, |b| *b == b'\t').nth(1).unwrap().to_vec();
            entries.retain(|entry| rest.iter().any(|r| r.path == path(entry)));
            entries
        };
        let before = index(f);
        let request = CommitRequest {
            files: mine
                .iter()
                .map(|record| Fixture::id(OsStr::from_bytes(&record.path)))
                .collect(),
            message: message.into(),
            expected_head: Some(f.cmd(&["rev-parse", "HEAD"])),
        };
        let made = f.git.commit(&f.ctx, f.path(), &request).await.unwrap();
        assert_eq!(made, f.cmd(&["rev-parse", "HEAD"]));
        let argv = ["diff-tree", "--no-commit-id", "--no-renames", "-r", "-z"];
        let has = git(f, &[&argv[..], &["HEAD"]].concat(), b"", None);
        let key = |r: &Record| (r.path.clone(), r.about.clone());
        let sorted = |records: &[Record]| records.iter().map(key).collect::<BTreeMap<_, _>>();
        assert_eq!(sorted(&records(&has)), sorted(&mine));
        let object = f.cmd(&["cat-file", "commit", "HEAD"]);
        assert!(object.ends_with(message), "{object}");
        assert_eq!(index(f), before, "what is staged of the others");

        let left = f.summary().await;
        truth = self::truth(f);
        check_summary(&left.files, &truth);
        let mut plain = truth.plain.clone();
        plain.sort_by_key(key);
        let mut rest = rest;
        rest.sort_by_key(key);
        assert_eq!(plain, rest);
    }
    assert_eq!(git(f, &["rev-parse", "HEAD^{tree}"], b"", None), truth.tree);
    let status = git(f, &["status", "--porcelain", "-uall"], b"", None);
    assert!(status.is_empty(), "{}", show(&status));
}

/// Every name with every content.
async fn table(change: Change) {
    let f = Fixture::new();
    let groups: Vec<_> = (0..NAMES.len() * CONTENTS)
        .map(|n| Group {
            number: n,
            name: number(NAMES[n % NAMES.len()], n),
            content: n / NAMES.len(),
            change,
            opened: (n % NAMES.len() + n / NAMES.len() + change as usize).is_multiple_of(3),
        })
        .collect();
    self::change(&f, &groups, &[], &[]);
    check(&f, &groups).await;
}
macro_rules! tables {
    ($($name:ident: $change:ident,)*) => {$(
        #[tokio::test]
        async fn $name() {
            table(Change::$change).await;
        }
    )*};
}
tables! {
    modified: Modified,
    new: New,
    deleted: Deleted,
    renamed: Renamed,
    file_to_link: FileToLink,
    link_to_file: LinkToFile,
    file_to_folder: FileToFolder,
    folder_to_file: FolderToFile,
    folder_to_link: FolderToLink,
    link_to_folder: LinkToFolder,
    mode_only: Mode,
}

/// Every change under these settings, and then a worktree, a commit in it, and
/// both kinds of merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorktreePhase {
    Full,
    SkippedUnsafeAncestors,
}

async fn configured(
    early: &[[&str; 2]],
    late: &[[&str; 2]],
    prepare: impl Fn(&Fixture),
) -> WorktreePhase {
    let f = Fixture::new();
    let groups: Vec<_> = (0..CHANGES.len() * 4)
        .map(|n| Group {
            number: n,
            name: number(NAMES[(n * 5) % NAMES.len()], n),
            content: (n / 4) % CONTENTS,
            // With the number's parity, each change is in both halves.
            change: CHANGES[n % CHANGES.len()],
            opened: true,
        })
        .collect();
    change(&f, &groups, early, late);
    prepare(&f);
    check(&f, &groups).await;

    let repo = f.git.discover(&f.ctx, f.path()).await.unwrap().repo;
    let beside = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let beside_dir = std::fs::canonicalize(beside.path()).unwrap();
    let mut phase = WorktreePhase::Full;
    for (n, mode) in [MergeMode::NoFf, MergeMode::FfOnly].into_iter().enumerate() {
        let branch = format!("work-{n}");
        let leaf = beside_dir.join(&branch);
        f.git
            .create_branch(&f.ctx, &repo, &branch, "HEAD", MARK)
            .await
            .unwrap();
        let file = format!("from {branch}");
        let (made, used_worktree) = match f.git.create_leaf(&repo, &leaf) {
            Ok(_) => {
                let entry = f.git.add_worktree(&f.ctx, &repo, &leaf, &branch).await;
                assert_eq!(entry.unwrap().branch, Some(branch.clone()));
                std::fs::write(leaf.join(&file), "new\n").unwrap();
                let request = f.request(&[&file], "worker");
                let made = f.git.commit(&f.ctx, &leaf, &request).await.unwrap();
                (made, true)
            }
            Err(atrium_git::GitError::Precondition(msg)) if msg.contains("ancestor") => {
                // Sandbox hosts can have foreign-owned ancestors outside our
                // control. Skip only worktree creation while still exercising
                // commit, merge_spec, merge (including post-merge hooks), and
                // delete_branch on the main checkout.
                phase = WorktreePhase::SkippedUnsafeAncestors;
                let hooks_arg = format!(
                    "core.hooksPath={}",
                    f.template_dir().join("hooks").display()
                );
                f.cmd(&["-c", &hooks_arg, "checkout", "-q", &branch]);
                f.write(&file, "new\n");
                let request = f.request(&[&file], "worker");
                let made = f.git.commit(&f.ctx, f.path(), &request).await.unwrap();
                f.cmd(&["-c", &hooks_arg, "checkout", "-q", "main"]);
                (made, false)
            }
            Err(e) => panic!("{e:?}"),
        };
        let spec = f
            .git
            .merge_spec(&f.ctx, f.path(), &branch, "main", mode)
            .await
            .unwrap();
        assert!(spec.blockers.is_empty(), "{:?}", spec.blockers);
        let merged = f.git.merge(&f.ctx, f.path(), &spec).await.unwrap();
        assert_eq!(merged, f.cmd(&["rev-parse", "HEAD"]));
        assert_eq!(merged == made, mode == MergeMode::FfOnly);
        if used_worktree {
            f.git
                .remove_worktree(&f.ctx, &repo, &leaf, owned(&f.git, &repo, &leaf), false)
                .await
                .unwrap();
        }
        let deleted = f
            .git
            .delete_branch(&f.ctx, &repo, &branch, Some(&made), true, MARK)
            .await
            .unwrap();
        assert_eq!(deleted, atrium_git::BranchDelete::Deleted);
    }
    assert!(f.cmd(&["status", "--porcelain"]).is_empty());
    phase
}

#[tokio::test]
async fn diff_settings() {
    let settings = [
        ["diff.noprefix", "true"],
        ["diff.mnemonicPrefix", "true"],
        ["diff.renames", "false"],
        ["diff.external", "false"],
        ["diff.context", "0"],
        ["diff.interHunkContext", "50"],
        ["diff.relative", "true"],
        ["diff.suppressBlankEmpty", "true"],
        ["diff.algorithm", "histogram"],
        ["diff.wordRegex", "."],
        ["diff.submodule", "log"],
        ["diff.statGraphWidth", "3"],
        ["core.quotePath", "false"],
    ];
    configured(&settings, &[], |_| ()).await;
}

#[tokio::test]
async fn display_and_status_settings() {
    let settings = [
        ["color.ui", "always"],
        ["color.diff", "always"],
        ["color.branch", "always"],
        ["column.ui", "always"],
        ["core.pager", "false"],
        ["core.abbrev", "40"],
        ["core.editor", "false"],
        ["status.showUntrackedFiles", "no"],
        ["status.relativePaths", "false"],
        ["status.short", "true"],
        ["log.showSignature", "true"],
        ["log.decorate", "full"],
    ];
    configured(&settings, &[], |_| ()).await;
}

#[tokio::test]
async fn line_ending_settings() {
    for value in ["true", "input"] {
        let settings = [["core.autocrlf", value]];
        configured(&settings, &[], |_| ()).await;
        // The blobs have the endings that the setting would have removed.
        configured(&[], &settings, |_| ()).await;
    }
}

#[tokio::test]
async fn signing() {
    const SIGNER: &str = "#!/bin/sh\ncat > /dev/null\nprintf '\\n[GNUPG:] SIG_CREATED D 1 8 00 0 0\\n' >&2\nprintf '%s\\n' '-----BEGIN PGP SIGNATURE-----' '' 'fake' '-----END PGP SIGNATURE-----'\n";
    let folder = tempfile::tempdir().unwrap();
    let signer = folder.path().join("signer");
    executable(&signer, SIGNER);
    let settings = [
        ["commit.gpgSign", "true"],
        ["gpg.program", signer.to_str().unwrap()],
    ];
    configured(&settings, &[], |_| ()).await;
}

#[tokio::test]
async fn merge_pull_and_rebase_settings() {
    let settings = [
        ["merge.ff", "only"],
        ["merge.log", "true"],
        ["merge.stat", "false"],
        ["merge.autoStash", "true"],
        ["pull.rebase", "true"],
        ["pull.ff", "only"],
        ["rebase.autoStash", "true"],
        ["branch.autoSetupRebase", "always"],
        ["branch.autoSetupMerge", "always"],
        ["commit.verbose", "true"],
        ["commit.status", "false"],
    ];
    configured(&settings, &[], |_| ()).await;
}

#[tokio::test]
async fn index_settings() {
    let settings = [
        ["core.splitIndex", "true"],
        ["core.untrackedCache", "true"],
        ["index.version", "4"],
        ["index.threads", "2"],
        ["core.safecrlf", "true"],
        ["core.preloadIndex", "false"],
    ];
    configured(&settings, &[], |_| ()).await;
}

#[tokio::test]
async fn a_hooks_path() {
    let folder = tempfile::tempdir().unwrap();
    let ran = folder.path().join("ran");
    let always = ["pre-commit", "commit-msg", "post-commit", "post-merge"];
    for name in always.into_iter().chain(["post-checkout"]) {
        let body = format!("#!/bin/sh\necho {name} >> '{}'\n", ran.display());
        executable(&folder.path().join(name), body);
    }
    let settings = [["core.hooksPath", folder.path().to_str().unwrap()]];
    let phase = configured(&[], &settings, |_| ()).await;
    let ran = std::fs::read_to_string(ran).unwrap();
    for name in always {
        assert!(ran.lines().any(|line| line == name), "{name}: {ran:?}");
    }
    if phase == WorktreePhase::Full {
        assert!(
            ran.lines().any(|line| line == "post-checkout"),
            "post-checkout: {ran:?}"
        );
    }
}

/// `git lfs install` leaves these, and they fail once git-lfs is gone.
#[tokio::test]
async fn failing_hooks_after_the_fact() {
    configured(&[], &[], |f| {
        for name in ["post-checkout", "post-commit", "post-merge", "pre-push"] {
            f.hook(
                name,
                "#!/bin/sh\necho 'git-lfs was not found on your path' >&2\nexit 2\n",
            );
        }
    })
    .await;
}
