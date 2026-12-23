//! One file's patch, read while git prints it.
//!
//! Git is asked for exactly that file (`exact_path`), so nothing here reads a
//! name. A hunk ends when the line counts of its `@@` are used up: until then
//! every line is content, whatever it looks like.

use crate::{changes::cut, runner::Collect};
use atrium_protocol::{
    git::{DiffLine, Hunk, LineKind},
    limits::{
        MAX_DIFF_LINE_BYTES, MAX_FILE_DIFF_BYTES, MAX_FILE_DIFF_RESPONSE_BYTES, MAX_PATH_BYTES,
        MAX_TEXT_BYTES,
    },
};
use std::{ffi::OsString, os::unix::ffi::OsStringExt};

/// What is kept of a line: enough for `cut` to see that it is too long.
const LINE_KEPT: usize = MAX_DIFF_LINE_BYTES + 8;
/// The rest of a serialized `FileDiff`: its id in hex, and the field names.
const ENVELOPE: usize = MAX_PATH_BYTES * 2 + 128;

/// A pathspec for this path and nothing else. A literal one also matches what
/// lies below the path, which a file that replaced a folder still has; a
/// pattern has to match the whole name.
pub(crate) fn exact_path(path: &[u8]) -> OsString {
    let mut spec = b":(top,glob)".to_vec();
    for byte in path {
        if *byte != b'/' {
            spec.push(b'\\');
        }
        spec.push(*byte);
    }
    OsString::from_vec(spec)
}

#[derive(Default)]
pub(crate) struct Patch {
    pub hunks: Vec<Hunk>,
    /// Lines over a limit. Once one is left out, so are all that follow.
    pub omitted: u64,
    size: usize,
    raw: usize,
    line: Vec<u8>,
    line_len: usize,
    old_no: u32,
    new_no: u32,
    old_left: u32,
    new_left: u32,
}

impl Collect for Patch {
    fn feed(&mut self, chunk: &[u8]) {
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            let text = part.strip_suffix(b"\n").unwrap_or(part);
            let keep = text.len().min(LINE_KEPT.saturating_sub(self.line.len()));
            self.line.extend_from_slice(&text[..keep]);
            self.line_len += part.len();
            if text.len() < part.len() {
                self.end_line();
            }
        }
    }
}

impl Patch {
    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        self.raw += std::mem::take(&mut self.line_len);
        let in_hunk = self.old_left > 0 || self.new_left > 0;
        match line.split_first() {
            // It follows the line it is about, which may be the hunk's last.
            Some((b'\\', text)) if !self.hunks.is_empty() || self.omitted > 0 => {
                self.push(LineKind::NoNewlineMarker, text)
            }
            Some((b'+', text)) if in_hunk => self.push(LineKind::Added, text),
            Some((b'-', text)) if in_hunk => self.push(LineKind::Removed, text),
            Some((_, text)) if in_hunk => self.push(LineKind::Context, text),
            None if in_hunk => self.push(LineKind::Context, b""),
            _ if line.starts_with(b"@@ ") => self.start_hunk(&line),
            _ => (),
        }
    }

    fn start_hunk(&mut self, line: &[u8]) {
        let text = String::from_utf8_lossy(line);
        let mut ranges = text.split(' ').skip(1).map(|range| {
            let range = range.trim_start_matches(['-', '+']);
            let (start, count) = range.split_once(',').unwrap_or((range, "1"));
            (start.parse().unwrap_or(0), count.parse().unwrap_or(0))
        });
        let (old_start, old_lines) = ranges.next().unwrap_or_default();
        let (new_start, new_lines) = ranges.next().unwrap_or_default();
        (self.old_no, self.new_no) = (old_start, new_start);
        (self.old_left, self.new_left) = (old_lines, new_lines);
        let hunk = Hunk {
            old_start,
            old_lines,
            new_start,
            new_lines,
            header: cut(&text, MAX_TEXT_BYTES),
            lines: vec![],
        };
        // A hunk always has lines: without it, they are the ones counted.
        if self.fits(serde_json::to_vec(&hunk).expect("serialize").len()) {
            self.hunks.push(hunk);
        }
    }

    fn push(&mut self, kind: LineKind, text: &[u8]) {
        let old = matches!(kind, LineKind::Context | LineKind::Removed);
        let new = matches!(kind, LineKind::Context | LineKind::Added);
        let text = String::from_utf8_lossy(text);
        let rendered = cut(&text, MAX_DIFF_LINE_BYTES);
        let item = DiffLine {
            kind,
            old_no: old.then_some(self.old_no),
            new_no: new.then_some(self.new_no),
            cut: rendered != text,
            text: rendered,
        };
        self.old_no += u32::from(old);
        self.new_no += u32::from(new);
        self.old_left = self.old_left.saturating_sub(u32::from(old));
        self.new_left = self.new_left.saturating_sub(u32::from(new));
        if self.fits(serde_json::to_vec(&item).expect("serialize").len())
            && let Some(hunk) = self.hunks.last_mut()
        {
            hunk.lines.push(item);
        } else {
            self.omitted += 1;
        }
    }

    fn fits(&mut self, serialized: usize) -> bool {
        let size = self.size + serialized + 1;
        let fits =
            self.raw <= MAX_FILE_DIFF_BYTES && size + ENVELOPE <= MAX_FILE_DIFF_RESPONSE_BYTES;
        // Past the limit for good: a shorter line later must not be taken.
        self.size = if fits { size } else { usize::MAX / 2 };
        fits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(patch: &[u8], chunk: usize) -> Patch {
        let mut parsed = Patch::default();
        for part in patch.chunks(chunk) {
            parsed.feed(part);
        }
        parsed
    }

    /// Two sections (a type change), content that looks like headers, and no
    /// newline at the end of either side; whatever the size of the reads.
    #[test]
    fn content_is_never_taken_for_a_header() {
        let patch = b"diff --git a/x b/x\ndeleted file mode 100644\n--- a/x\n+++ /dev/null\n\
            @@ -1,5 +0,0 @@\n--- old\n-diff --git a/x b/x\n-@@ -1 +1 @@\n-+++ b/x\n-\n\
            \\ No newline at end of file\n\
            diff --git a/x b/x\nnew file mode 120000\n--- /dev/null\n+++ b/x\n\
            @@ -0,0 +1 @@\n+++ i;\n\\ No newline at end of file\n";
        for chunk in [1, 2, 7, patch.len()] {
            let parsed = read(patch, chunk);
            let lines = |n: usize| -> Vec<_> {
                parsed.hunks[n]
                    .lines
                    .iter()
                    .map(|l| (l.kind, l.old_no, l.new_no, l.text.as_str()))
                    .collect()
            };
            assert_eq!(parsed.hunks.len(), 2);
            assert_eq!(parsed.omitted, 0);
            let removed = |n, text| (LineKind::Removed, Some(n), None, text);
            let marker = (
                LineKind::NoNewlineMarker,
                None,
                None,
                " No newline at end of file",
            );
            assert_eq!(
                lines(0),
                [
                    removed(1, "-- old"),
                    removed(2, "diff --git a/x b/x"),
                    removed(3, "@@ -1 +1 @@"),
                    removed(4, "+++ b/x"),
                    removed(5, ""),
                    marker,
                ]
            );
            assert_eq!(
                lines(1),
                [(LineKind::Added, None, Some(1), "++ i;"), marker]
            );
        }
    }

    #[test]
    fn every_line_is_kept_or_counted() {
        let count = 40_000;
        let mut patch = format!("@@ -1,{count} +0,0 @@\n").into_bytes();
        for n in 0..count {
            patch.extend_from_slice(format!("--- {n}{}\n", "x".repeat(200)).as_bytes());
        }
        patch.extend_from_slice(b"@@ -50000 +1 @@\n-a\n+b\n");
        let parsed = read(&patch, 8192);
        assert_eq!(parsed.hunks.len(), 1);
        let kept = parsed.hunks[0].lines.len() as u64;
        assert!(kept > 1000);
        assert_eq!(kept + parsed.omitted, count + 2);
    }

    #[test]
    fn a_long_line_is_not_held_in_memory() {
        let mut parsed = Patch::default();
        parsed.feed(b"@@ -0,0 +1,2 @@\n+");
        for _ in 0..100 {
            parsed.feed(&[b'x'; 8192]);
        }
        assert!(parsed.line.len() <= LINE_KEPT);
        parsed.feed(b"\n+short\n");
        assert!(parsed.hunks[0].lines[0].cut);
        assert!(!parsed.hunks[0].lines[1].cut);
        assert_eq!(parsed.hunks[0].lines[1].new_no, Some(2));
    }

    #[test]
    fn exact_path_escapes_every_byte_but_the_separator() {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(exact_path(b"a/*").as_bytes(), b":(top,glob)\\a/\\*");
    }
}
