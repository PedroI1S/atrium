//! D-219 (under D-218, rev 4 §2): the conservative token scan that is the
//! floor of "a directory change always asks". It knows no grammar: quote
//! characters and backslashes are dropped, and the rest splits into tokens
//! on whitespace, the shell's operators and punctuation (`; & | ( ) { } < >
//! ` `` ` `` `$ ,`) and `=`. The scanned text changes directory when:
//! - a token's last path component (after the last `/`), folded as CR-19
//!   folds a command word (ASCII case, `ſ` U+017F → `s`, `K` U+212A → `k`),
//!   is `cd`, `chdir`, `pushd` or `popd`;
//! - a token that starts with `-` holds `--chdir`;
//! - or the text has a token whose last component is `env`, and a token
//!   that starts with `-` is a short-option cluster holding a `C` after its
//!   dash (`-C`, `-iC…`, `-iiiiiiiiC`, `-S-C…` once quotes are dropped, at
//!   any length), or ends in `--` and a prefix of `chdir` (`--c`, `-S--ch`,
//!   as GNU `env` reads an attached `-S` payload).
//!
//! A backslash-newline is a line continuation in every shell, and inside
//! quotes it may become one in a nested script (`sh -c "c\\<LF>d"`), at a
//! quoting depth that depends on the quotes around each one: a
//! double-quoted layer halves a run of backslashes, a single-quoted one
//! keeps it, and both can sit in one word (`eval 'echo x\\<LF>'"c\\<LF>d
//! sub"`, M1-57 review round 3, finding 2). So each backslash-newline is
//! read both ways, independently: as a split and as a join (`c\<LF>d` is
//! `cd`, Neon round 25 finding 2; `x\\<LF>c\<LF>d` splits the first and
//! joins the second, M1-57 review rounds 1 and 2). Any reading counts.
//! The scan keeps every token the readings can be in (an NFA): a
//! continuation adds the token that starts there, a separator leaves one.
//! At most [`MAX_TOKS`] distinct ones are kept; past that the text counts
//! as a directory change (it errs toward asking).
//!
//! Used on the raw text of a command line (`evaluate::text_changes_dir`)
//! and on every word of every unit `dev`'s lexer produced
//! (`dev::shell::changes_dir`, Neon round 25 finding 3), so a payload `dev`
//! decodes (`printf`, `echo -e`) counts too. It errs toward asking and
//! never makes a line Allow. One pass with fixed buffers and no allocation,
//! charged before it runs (§8; `DirScan::feed_charged`).

use crate::policy::model::ComputeBudget;

const NAMES: [&[u8]; 4] = [b"cd", b"chdir", b"pushd", b"popd"];
/// The bytes kept of a token's last component. A longer last component is
/// no name.
const CAP: usize = 8;
const CHDIR: &[u8; 5] = b"chdir";
/// The most distinct tokens one scan keeps at once (one per continuation
/// since the last separator, duplicates merged).
const MAX_TOKS: usize = 16;

/// One token so far, as much of it as the scan reads.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Tok {
    /// Bytes so far, up to 2.
    len: u8,
    /// It starts with `-`.
    dashed: bool,
    /// A short-option cluster: `-` then anything but `-`.
    short: bool,
    last: [u8; CAP],
    last_len: u8,
    last_long: bool,
    /// The previous byte was `-` (for `--`).
    prev_dash: bool,
    /// After a `--`: how many bytes of `chdir` follow it so far; `None`
    /// when no `--` is open or what follows is no prefix of `chdir`.
    long: Option<u8>,
}

const EMPTY: Tok = Tok {
    len: 0,
    dashed: false,
    short: false,
    last: [0; CAP],
    last_len: 0,
    last_long: false,
    prev_dash: false,
    long: None,
};

impl Tok {
    /// Adds one byte: `raw` as written (for options), `folded` for the
    /// last component's name. Says whether the token now holds a `C` in a
    /// short-option cluster, and whether it holds `--chdir`.
    fn push(&mut self, raw: u8, folded: u8) -> (bool, bool) {
        match self.len {
            0 => self.dashed = raw == b'-',
            1 => self.short = self.dashed && raw != b'-',
            _ => {}
        }
        self.len = (self.len + 1).min(2);
        if raw == b'/' {
            self.last_len = 0;
            self.last_long = false;
        } else if usize::from(self.last_len) < CAP {
            self.last[usize::from(self.last_len)] = folded;
            self.last_len += 1;
        } else {
            self.last_long = true;
        }
        let mut cap_c = false;
        let mut chdir = false;
        if self.dashed {
            cap_c = self.short && raw == b'C';
            self.long = if raw == b'-' && self.prev_dash {
                Some(0)
            } else {
                match self.long {
                    Some(k) if usize::from(k) < CHDIR.len() && raw == CHDIR[usize::from(k)] => {
                        Some(k + 1)
                    }
                    _ => None,
                }
            };
            chdir = self.long == Some(CHDIR.len() as u8);
        }
        self.prev_dash = raw == b'-';
        (cap_c, chdir)
    }

    /// What the finished token says: (a name that changes directory, `env`,
    /// a `--` with a prefix of `chdir`).
    fn end(&self) -> (bool, bool, bool) {
        if self.len == 0 {
            return (false, false, false);
        }
        let last = &self.last[..usize::from(self.last_len)];
        let name = !self.last_long && NAMES.contains(&last);
        let is_env = !self.last_long && last == b"env";
        (name, is_env, self.long.is_some_and(|k| k >= 1))
    }
}

/// The scan over words or texts fed one by one: each `feed` ends its
/// tokens at its end, and `env` and a `-C` form may come from different
/// words (or readings).
pub(super) struct DirScan {
    toks: [Tok; MAX_TOKS],
    n: usize,
    env: bool,
    short_c: bool,
    found: bool,
}

/// The separators: a byte that ends every token.
fn separates(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t'
            | b'\n'
            | b'\r'
            | b';'
            | b'&'
            | b'|'
            | b'('
            | b')'
            | b'{'
            | b'}'
            | b'<'
            | b'>'
            | b'`'
            | b'$'
            | b','
            | b'='
    )
}

impl DirScan {
    pub(super) const fn new() -> Self {
        Self {
            toks: [EMPTY; MAX_TOKS],
            n: 1,
            env: false,
            short_c: false,
            found: false,
        }
    }

    /// Ends every token kept, and records what each says.
    fn end_all(&mut self) {
        for t in &self.toks[..self.n] {
            let (cd, e, c) = t.end();
            self.found |= cd;
            self.env |= e;
            self.short_c |= c;
        }
    }

    /// A separator: every token ends, and one empty token is left.
    fn split(&mut self) {
        self.end_all();
        self.toks[0] = EMPTY;
        self.n = 1;
    }

    /// A backslash-newline: each token ends here in the reading that
    /// splits it, and goes on in the one that joins it; an empty token
    /// starts here too. Duplicates are merged; past `MAX_TOKS` the text
    /// counts as a directory change.
    fn branch(&mut self) {
        self.end_all();
        let mut kept = 0;
        for i in 0..self.n {
            let t = self.toks[i];
            if !self.toks[..kept].contains(&t) {
                self.toks[kept] = t;
                kept += 1;
            }
        }
        self.n = kept;
        if self.toks[..self.n].contains(&EMPTY) {
            return;
        }
        if self.n == MAX_TOKS {
            self.found = true;
            return;
        }
        self.toks[self.n] = EMPTY;
        self.n += 1;
    }

    fn push(&mut self, raw: u8, folded: u8) {
        for t in &mut self.toks[..self.n] {
            let (cap_c, chdir) = t.push(raw, folded);
            self.short_c |= cap_c;
            self.found |= chdir;
        }
    }

    /// Reads `text` as a whole word or text, to its end.
    fn feed(&mut self, text: &str) {
        self.toks[0] = EMPTY;
        self.n = 1;
        let mut bs_run = 0usize;
        for ch in text.chars() {
            if self.found {
                return;
            }
            let run = bs_run;
            // a quote character is dropped, so it doesn't end a run either:
            // `'c\''<LF>d'` is `c\<LF>d` to a nested shell (round 5, review
            // round 4, finding 1)
            bs_run = match ch {
                '\\' => run + 1,
                '\'' | '"' => run,
                _ => 0,
            };
            match ch {
                '\'' | '"' | '\\' => {}
                '\n' if run > 0 => self.branch(),
                c if c.is_ascii() && separates(c as u8) => self.split(),
                // CR-19's listed folds
                '\u{17F}' => self.push(0x80, b's'),
                '\u{212A}' => self.push(0x80, b'k'),
                c if c.is_ascii() => {
                    let b = c as u8;
                    self.push(b, b.to_ascii_lowercase());
                }
                // any other character is part of the token, and of no name
                _ => self.push(0x80, 0x80),
            }
        }
        self.split();
    }

    /// What `feed` costs on `text`, past the look itself: for each byte,
    /// the tokens it may be pushed onto (one more per backslash-newline
    /// since the last separator, up to `MAX_TOKS`), and for each
    /// backslash-newline, ending and merging the tokens (`MAX_TOKS` squared).
    /// One pass over the bytes.
    fn cost(text: &str) -> u64 {
        let mut cost = 0u64;
        let mut live = 1u64;
        let mut run = 0usize;
        for &b in text.as_bytes() {
            if b == b'\n' && run > 0 {
                live = (live + 1).min(MAX_TOKS as u64);
                cost += (MAX_TOKS * MAX_TOKS) as u64;
            } else if separates(b) {
                live = 1;
            }
            cost += live;
            // as `feed` reads a run: quote characters don't end it
            run = match b {
                b'\\' => run + 1,
                b'\'' | b'"' => run,
                _ => 0,
            };
        }
        cost
    }

    /// `feed`, charged first (§8): the look at the text (one unit per
    /// byte), then the scan (`cost`). `false`, with nothing read, once the
    /// budget is spent.
    pub(super) fn feed_charged(&mut self, text: &str, m: &mut ComputeBudget) -> bool {
        if m.charge(text.len() as u64 + 1).is_err() {
            return false;
        }
        if m.charge(Self::cost(text) + 1).is_err() {
            return false;
        }
        self.feed(text);
        true
    }

    /// Whether what was fed changes directory (D-219): in any reading.
    pub(super) fn done(self) -> bool {
        self.found || (self.env && self.short_c)
    }
}

/// Whether `text` changes directory, by the scan above, charged first
/// (§8). `None` once the budget is spent.
pub(super) fn changes_dir_charged(text: &str, m: &mut ComputeBudget) -> Option<bool> {
    let mut s = DirScan::new();
    s.feed_charged(text, m).then(|| s.done())
}

/// Whether `text` changes directory, by the scan above (uncharged).
#[cfg(test)]
fn changes_dir(text: &str) -> bool {
    let mut s = DirScan::new();
    s.feed(text);
    s.done()
}

#[cfg(test)]
mod tests {
    use super::changes_dir;

    #[test]
    fn names_options_and_folds() {
        for t in [
            "cd sub",
            "/usr/bin/CD sub",
            "time -p c\\\nd sub",
            "x; po\\\npd",
            "pu\u{17f}hd sub",
            "env -u X -iC./././sub ls",
            "env -iiiiiiiiC sub ls",
            "env -S'--chdir sub ls'",
            "env -S'--c sub ls'",
            "env -S'-C./././sub ls'",
            "e\\nv -\\\nC sub ls",
            "env -\\\n-ch\\\ndir sub ls",
            "echo x\\\\\ncd sub",
            "echo --chdir",
            "echo x\\\\\nc\\\nd sub",
            "eval \"echo x\\\\\\\\\nc\\\\\nd sub\"",
            "x\\\\\\\\\\\\\\\\\ny\\\\\\\\\nc\\\\\nd sub",
            // M1-57 review round 3, finding 2: equal runs, the first split
            // (single-quoted) and the second joined (double-quoted)
            "eval 'echo x\\\\\n'\"c\\\\\nd sub\"",
            "echo x\\\\\\\\\nc\\\\\\\\\nd sub",
            // and a join after a split after a join
            "p\\\nu\\\nx\\\nc\\\nd sub",
            // review round 4, finding 1: a quote between the backslash and
            // the newline (`'c\''<LF>d sub'` is `c\<LF>d sub`)
            "eval 'c\\''\nd sub'",
            "eval 'c\\'\"\"'\nd sub'",
            "eval 'env -\\''\nC sub ls'",
            "repeat 1 sh -c \"eval 'c\\\\''\nd sub'\"",
            "repeat 1 eval \"eval 'c\\\\'\\\"\\\"'\nd sub'\"",
        ] {
            assert!(changes_dir(t), "{t:?}");
        }
        for t in [
            "ls --color=auto sub",
            "env ls --color=auto",
            "ls -C sub",
            "echo 'pu\u{17f}h'",
            "cat sub/x",
            "env -i make",
            "echo dc",
            "echo a\\\nb\\\nc",
            "make \\\n  -j8 \\\n  all",
        ] {
            assert!(!changes_dir(t), "{t:?}");
        }
    }

    /// Past `MAX_TOKS` distinct tokens at once, the text counts; repeated
    /// pieces merge, and a few continuations don't count.
    #[test]
    fn too_many_readings_count() {
        let pieces = |n: usize| (0..n).map(|i| format!("{i:02}\\\n")).collect::<String>();
        assert!(changes_dir(&pieces(super::MAX_TOKS + 2)));
        assert!(!changes_dir(&pieces(4)));
        assert!(!changes_dir(&"ab\\\n".repeat(200)));
    }
}
