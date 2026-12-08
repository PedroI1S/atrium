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
//! quotes it may become one in a nested script (`sh -c "c\\<LF>d"`), so the
//! text is read three times: with every backslash-newline joined (`c\<LF>d`
//! is `cd`, Neon round 25 finding 2), with it splitting, as before, and
//! joined only after an odd run of backslashes, as one shell reads it
//! (`x\\<LF>c\<LF>d`: an escaped backslash and a line break, then `cd`;
//! M1-57 review round 1, finding 2). Either reading counts.
//!
//! Used on the raw text of a command line (`evaluate::text_changes_dir`)
//! and on every word of every unit `dev`'s lexer produced
//! (`dev::shell::changes_dir`, Neon round 25 finding 3), so a payload `dev`
//! decodes (`printf`, `echo -e`) counts too. It errs toward asking and
//! never makes a line Allow. One pass per reading with fixed buffers and no
//! allocation, charged before it runs (§8; `DirScan::feed_charged`).

use crate::policy::model::ComputeBudget;

const NAMES: [&[u8]; 4] = [b"cd", b"chdir", b"pushd", b"popd"];
/// The bytes kept of a token's start and of its last component. A longer
/// last component is no name; the start is only read for `-`.
const CAP: usize = 8;
const CHDIR: &[u8; 5] = b"chdir";

/// One token so far.
#[derive(Clone, Copy)]
struct Tok {
    head: [u8; CAP],
    head_len: usize,
    last: [u8; CAP],
    last_len: usize,
    last_long: bool,
    len: usize,
    /// The previous byte was `-` (for `--`).
    prev_dash: bool,
    /// A short-option token (`-x…`, not `--…`) with a `C` after its dash.
    cap_c: bool,
    /// After a `--`: how many bytes of `chdir` follow it so far; `None`
    /// when no `--` is open or what follows is no prefix of `chdir`.
    long: Option<usize>,
    /// The token holds `--chdir`.
    chdir: bool,
}

const EMPTY: Tok = Tok {
    head: [0; CAP],
    head_len: 0,
    last: [0; CAP],
    last_len: 0,
    last_long: false,
    len: 0,
    prev_dash: false,
    cap_c: false,
    long: None,
    chdir: false,
};

impl Tok {
    fn dashed(&self) -> bool {
        self.head_len > 0 && self.head[0] == b'-'
    }

    /// Adds one byte: `raw` as written (for options), `folded` for the
    /// last component's name.
    fn push(&mut self, raw: u8, folded: u8) {
        if self.head_len < CAP {
            self.head[self.head_len] = raw;
            self.head_len += 1;
        }
        self.len += 1;
        if raw == b'/' {
            self.last_len = 0;
            self.last_long = false;
        } else if self.last_len < CAP {
            self.last[self.last_len] = folded;
            self.last_len += 1;
        } else {
            self.last_long = true;
        }
        if self.dashed() {
            // a short-option cluster: `-` then anything but `-`
            if self.len >= 2 && self.head[1] != b'-' && raw == b'C' {
                self.cap_c = true;
            }
            self.long = if raw == b'-' && self.prev_dash {
                Some(0)
            } else {
                match self.long {
                    Some(k) if k < CHDIR.len() && raw == CHDIR[k] => Some(k + 1),
                    _ => None,
                }
            };
            if self.long == Some(CHDIR.len()) {
                self.chdir = true;
            }
        }
        self.prev_dash = raw == b'-';
    }

    /// What the finished token says: (a directory change, `env`, a `-C`
    /// form).
    fn end(&self) -> (bool, bool, bool) {
        if self.len == 0 {
            return (false, false, false);
        }
        let last = &self.last[..self.last_len];
        let name = !self.last_long && NAMES.contains(&last);
        let is_env = !self.last_long && last == b"env";
        let short = self.cap_c || self.long.is_some_and(|k| k >= 1);
        (name || self.chdir, is_env, short)
    }
}

/// One reading of a text, fed word by word (or as one text).
struct Reading {
    tok: Tok,
    /// How a backslash-newline is read.
    join: Join,
    /// The backslashes just before this character.
    bs_run: usize,
    env: bool,
    short_c: bool,
    found: bool,
}

/// How a [`Reading`] reads a backslash-newline.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Join {
    /// Always a continuation.
    Always,
    /// Never: the newline splits.
    Never,
    /// After an odd run of backslashes only (one shell's reading).
    Odd,
}

impl Reading {
    const fn new(join: Join) -> Self {
        Self {
            tok: EMPTY,
            join,
            bs_run: 0,
            env: false,
            short_c: false,
            found: false,
        }
    }

    fn split(&mut self) {
        let (cd, e, c) = self.tok.end();
        self.found |= cd;
        self.env |= e;
        self.short_c |= c;
        self.tok = EMPTY;
    }

    fn feed(&mut self, text: &str) {
        for ch in text.chars() {
            if self.found {
                return;
            }
            let run = self.bs_run;
            self.bs_run = if ch == '\\' { run + 1 } else { 0 };
            let joined = match self.join {
                Join::Always => run > 0,
                Join::Never => false,
                Join::Odd => run % 2 == 1,
            };
            match ch {
                '\'' | '"' | '\\' => {}
                '\n' if joined => {}
                ' ' | '\t' | '\n' | '\r' | ';' | '&' | '|' | '(' | ')' | '{' | '}' | '<' | '>'
                | '`' | '$' | ',' | '=' => self.split(),
                // CR-19's listed folds
                '\u{17F}' => self.tok.push(0x80, b's'),
                '\u{212A}' => self.tok.push(0x80, b'k'),
                c if c.is_ascii() => {
                    let b = c as u8;
                    self.tok.push(b, b.to_ascii_lowercase());
                }
                // any other character is part of the token, and of no name
                _ => self.tok.push(0x80, 0x80),
            }
        }
    }

    fn done(&mut self) -> bool {
        self.split();
        self.found || (self.env && self.short_c)
    }
}

/// The scan over words or texts fed one by one: each `feed` ends a token
/// at its end, and `env` and a `-C` form may come from different words.
pub(super) struct DirScan {
    joined: Reading,
    split: Reading,
    odd: Reading,
}

impl DirScan {
    pub(super) const fn new() -> Self {
        Self {
            joined: Reading::new(Join::Always),
            split: Reading::new(Join::Never),
            odd: Reading::new(Join::Odd),
        }
    }

    /// Reads `text` as a whole word or text, in the three readings.
    fn feed(&mut self, text: &str) {
        for r in [&mut self.joined, &mut self.split, &mut self.odd] {
            r.feed(text);
            r.split();
            r.bs_run = 0;
        }
    }

    /// `feed`, charged first (§8): a look for a backslash-newline (one unit
    /// per byte), then the readings, one unit per byte each. With no
    /// backslash-newline in `text` the three readings read it alike (each
    /// feed starts a new token), so it is read once and what it says goes
    /// to all three. `false`, with nothing read, once the budget is spent.
    pub(super) fn feed_charged(&mut self, text: &str, m: &mut ComputeBudget) -> bool {
        let n = text.len() as u64 + 1;
        if m.charge(n).is_err() {
            return false;
        }
        let continued = text.as_bytes().windows(2).any(|w| w == b"\\\n");
        if m.charge(if continued { 3 * n } else { n }).is_err() {
            return false;
        }
        if continued {
            self.feed(text);
        } else {
            let mut once = Reading::new(Join::Never);
            once.feed(text);
            once.split();
            for r in [&mut self.joined, &mut self.split, &mut self.odd] {
                r.found |= once.found;
                r.env |= once.env;
                r.short_c |= once.short_c;
            }
        }
        true
    }

    /// Whether what was fed changes directory (D-219).
    pub(super) fn done(mut self) -> bool {
        let a = self.joined.done();
        let b = self.split.done();
        let c = self.odd.done();
        a || b || c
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
        ] {
            assert!(!changes_dir(t), "{t:?}");
        }
    }
}
