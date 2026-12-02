//! `dev`'s frozen tables, as test fixtures only (CR-P5-2, closed in P5 under
//! D-176 item 4; P5 review 1, finding 11).
//!
//! `dev`'s evaluator (`shell.rs`, `words.rs`, `deny.rs`, `engine.rs`'s
//! search tables) is deleted. The P0 parity tests in `limits.rs` and
//! `tools.rs` still compare rev 4's tables with the values `dev` had at
//! `5c4d154f`; those values live here, compiled only under `cfg(test)`, so
//! no live module keeps a dead copy.

/// `dev`'s `deny.rs`.
pub(super) mod deny {
    pub(crate) const MAX_BYTES: usize = 128 * 1024;
    pub(crate) const DOWNLOADERS: &[&str] = &["curl", "wget", "fetch"];
    pub(crate) const PRIV: &[&str] = &["sudo", "sudoedit", "su", "doas", "pkexec", "run0"];
}

/// `dev`'s `shell.rs`.
pub(super) mod shell {
    pub(crate) const MAX_UNITS: usize = 512;
    pub(crate) const MAX_DEPTH: u8 = 6;
    pub(crate) const RESERVED: &[&str] = &[
        "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
        "function", "select", "{", "}", "!", "[[", "coproc",
    ];
    pub(crate) const SHELLS: &[&str] = &[
        "sh", "bash", "zsh", "dash", "ksh", "fish", "ash", "csh", "tcsh", "mksh", "yash", "rbash",
        "posh", "elvish", "xonsh",
    ];
    pub(crate) const COMMAND_RUNNERS: &[&str] = &[
        "ssh",
        "mosh",
        "autossh",
        "nsenter",
        "unshare",
        "docker",
        "podman",
        "nerdctl",
        "kubectl",
        "oc",
        "lxc",
        "incus",
        "machinectl",
        "systemd-run",
        "systemd-nspawn",
        "firejail",
        "bwrap",
        "flatpak-spawn",
        "toolbox",
        "distrobox",
        "distrobox-enter",
        "multipass",
        "vagrant",
        "limactl",
        "colima",
        "su",
        "runuser",
        "setpriv",
        "parallel",
    ];
}

/// `dev`'s `words.rs`.
pub(super) mod words {
    pub(crate) const MAX_USES: usize = 4096;
    pub(crate) const MAX_PATHS: usize = 16384;
    pub(crate) const WRITERS: &[&str] = &[
        "rm",
        "mv",
        "cp",
        "tee",
        "touch",
        "chmod",
        "chown",
        "chgrp",
        "ln",
        "truncate",
        "install",
        "mkdir",
        "rmdir",
        "rsync",
        "unlink",
        "shred",
        "patch",
        "ed",
        "ex",
        "wipefs",
        "blkdiscard",
    ];
    pub(crate) const READERS: &[&str] = &[
        "cat",
        "head",
        "tail",
        "less",
        "more",
        "wc",
        "ls",
        "stat",
        "file",
        "grep",
        "egrep",
        "fgrep",
        "rg",
        "ag",
        "ack",
        "diff",
        "cmp",
        "md5",
        "md5sum",
        "shasum",
        "sha1sum",
        "sha256sum",
        "du",
        "df",
        "tree",
        "echo",
        "printf",
        "which",
        "whereis",
        "type",
        "readlink",
        "realpath",
        "basename",
        "dirname",
        "test",
        "[",
        "pwd",
        "sort",
        "uniq",
        "cut",
        "tr",
        "nl",
        "od",
        "xxd",
        "hexdump",
        "strings",
        "bat",
        "jq",
        "column",
        "fold",
        "expand",
        "true",
        "false",
        "id",
        "whoami",
        "uname",
        "date",
        "cd",
        "pushd",
        "popd",
        "find",
        "open",
        "spctl",
        "mdls",
        "mdfind",
        "codesign",
        "awk",
        "gawk",
        "mawk",
        "sed",
        "perl",
    ];
}

/// `dev`'s `engine.rs` search-flag and git-credential tables.
pub(super) mod engine {
    pub(crate) const RG_BOOL_S: &str = "iSsnNHIlcovwxuaUFPq0pb";
    pub(crate) const RG_VAL_S: &str = "egtTmABCdjMEr";
    pub(crate) const RG_BOOL_L: &[&str] = &[
        "hidden",
        "no-ignore",
        "no-ignore-vcs",
        "no-ignore-dot",
        "no-ignore-parent",
        "no-ignore-global",
        "no-ignore-files",
        "no-messages",
        "no-heading",
        "heading",
        "line-number",
        "no-line-number",
        "with-filename",
        "no-filename",
        "ignore-case",
        "smart-case",
        "case-sensitive",
        "count",
        "count-matches",
        "files-with-matches",
        "files-without-match",
        "only-matching",
        "invert-match",
        "word-regexp",
        "line-regexp",
        "fixed-strings",
        "multiline",
        "multiline-dotall",
        "text",
        "binary",
        "unrestricted",
        "files",
        "type-list",
        "json",
        "column",
        "no-column",
        "vimgrep",
        "trim",
        "pretty",
        "quiet",
        "stats",
        "null",
        "no-config",
        "version",
        "help",
        "pcre2",
        "no-pcre2",
        "crlf",
        "include-zero",
        "byte-offset",
        "glob-case-insensitive",
        "no-glob-case-insensitive",
    ];
    pub(crate) const RG_VAL_L: &[&str] = &[
        "regexp",
        "glob",
        "iglob",
        "type",
        "type-not",
        "max-count",
        "after-context",
        "before-context",
        "context",
        "max-depth",
        "maxdepth",
        "threads",
        "max-columns",
        "encoding",
        "replace",
        "colors",
        "color",
        "sort",
        "sortr",
        "max-filesize",
        "path-separator",
        "engine",
        "context-separator",
        "type-add",
        "type-clear",
        "field-context-separator",
        "field-match-separator",
        "dfa-size-limit",
        "regex-size-limit",
    ];
    pub(crate) const GREP_BOOL_S: &str = "ivnclLoqswxhHEFGPaIrRzZbTUy0123456789";
    pub(crate) const GREP_VAL_S: &str = "emABCdD";
    pub(crate) const GREP_BOOL_L: &[&str] = &[
        "ignore-case",
        "no-ignore-case",
        "invert-match",
        "line-number",
        "count",
        "files-with-matches",
        "files-without-match",
        "only-matching",
        "quiet",
        "silent",
        "no-messages",
        "word-regexp",
        "line-regexp",
        "no-filename",
        "with-filename",
        "extended-regexp",
        "fixed-strings",
        "basic-regexp",
        "perl-regexp",
        "text",
        "null-data",
        "null",
        "byte-offset",
        "initial-tab",
        "recursive",
        "dereference-recursive",
        "no-group-separator",
    ];
    pub(crate) const GREP_VAL_L: &[&str] = &[
        "regexp",
        "max-count",
        "after-context",
        "before-context",
        "context",
        "directories",
        "devices",
        "include",
        "exclude",
        "exclude-dir",
        "label",
        "color",
        "colour",
        "binary-files",
        "group-separator",
    ];
    pub(crate) const GIT_CRED_SUFFIXES: &[&str] = &[
        ".aws/credentials",
        ".docker/config.json",
        ".kube/config",
        ".config/gh/hosts.yml",
        ".claude/.credentials.json",
        ".codex/auth.json",
        ".cargo/credentials",
        ".cargo/credentials.toml",
        ".config/git/credentials",
        ".azure/accesstokens.json",
    ];
    pub(crate) const GIT_CRED_NAMES: &[&str] = &[
        ".netrc",
        ".git-credentials",
        ".npmrc",
        ".claude.json",
        ".pypirc",
        ".pgpass",
        ".vault-token",
        ".env",
        ".bash_history",
        ".zsh_history",
        ".zhistory",
        ".sh_history",
        ".ksh_history",
        ".history",
        "fish_history",
        "accesstokens.json",
    ];
    pub(crate) const GIT_CRED_DIRS: &[&str] = &[
        ".ssh",
        ".gnupg",
        ".config/gcloud",
        ".gemini",
        ".aws/sso/cache",
        ".zsh_sessions",
        ".bash_sessions",
        "library/keychains",
    ];
}

/// `dev`'s Home read-only table, `atrium_protocol::policy::HOME_READONLY_COMMANDS`
/// at `5c4d154f`, moved here from `atrium-protocol` (D-177 item 2; review 2,
/// finding 11). Rev 4's live table is `policy::tools`; the P0 and P3 parity
/// tests compare it with this one.
pub(super) mod home_readonly {
    use atrium_protocol::policy::Recursion;

    /// A command Home allows without asking.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct ReadOnlyCommand {
        /// The argv prefix, e.g. `["git", "log"]`.
        pub(crate) prefix: &'static [&'static str],
        /// Flags that make it write, execute or configure something.
        pub(crate) forbidden: &'static [&'static str],
        /// If set, every further argument must be one of these flags.
        pub(crate) only: Option<&'static [&'static str]>,
        /// Whether it searches recursively (D-050).
        pub(crate) recursion: Recursion,
    }

    pub(crate) const GIT_FORBIDDEN: &[&str] = &[
        "--output",
        "--ext-diff",
        "--exec-path",
        "--config-env",
        "-c",
    ];

    const fn cmd(prefix: &'static [&'static str]) -> ReadOnlyCommand {
        ReadOnlyCommand {
            prefix,
            forbidden: &[],
            only: None,
            recursion: Recursion::Never,
        }
    }

    const fn git(sub: &'static [&'static str]) -> ReadOnlyCommand {
        ReadOnlyCommand {
            prefix: sub,
            forbidden: GIT_FORBIDDEN,
            only: None,
            recursion: Recursion::Never,
        }
    }

    pub(crate) const HOME_READONLY_COMMANDS: &[ReadOnlyCommand] = &[
        cmd(&["ls"]),
        cmd(&["pwd"]),
        cmd(&["cat"]),
        cmd(&["head"]),
        cmd(&["tail"]),
        cmd(&["wc"]),
        ReadOnlyCommand {
            prefix: &["file"],
            forbidden: &[
                "-C",
                "--compile",
                "-m",
                "--magic-file",
                "-f",
                "--files-from",
            ],
            only: None,
            recursion: Recursion::Never,
        },
        cmd(&["stat"]),
        cmd(&["du"]),
        cmd(&["df"]),
        cmd(&["which"]),
        cmd(&["uname"]),
        ReadOnlyCommand {
            prefix: &["date"],
            forbidden: &["-s", "--set", "-f", "--file"],
            only: None,
            recursion: Recursion::Never,
        },
        cmd(&["whoami"]),
        ReadOnlyCommand {
            prefix: &["tree"],
            forbidden: &["-o", "--output", "-R"],
            only: None,
            recursion: Recursion::Never,
        },
        ReadOnlyCommand {
            prefix: &["rg"],
            forbidden: &[
                "--pre",
                "--pre-glob",
                "-z",
                "--search-zip",
                "--hostname-bin",
                "-f",
                "--file",
            ],
            only: None,
            recursion: Recursion::Always,
        },
        ReadOnlyCommand {
            prefix: &["grep"],
            forbidden: &["-f", "--file"],
            only: None,
            recursion: Recursion::WithFlags(&[
                "-r",
                "-R",
                "--recursive",
                "--dereference-recursive",
                "-d",
                "--directories",
            ]),
        },
        git(&["git", "status"]),
        git(&["git", "log"]),
        git(&["git", "diff"]),
        git(&["git", "show"]),
        ReadOnlyCommand {
            prefix: &["git", "branch"],
            forbidden: GIT_FORBIDDEN,
            only: Some(&[
                "-a",
                "--all",
                "-r",
                "--remotes",
                "-v",
                "-vv",
                "--verbose",
                "--list",
                "-l",
                "--show-current",
            ]),
            recursion: Recursion::Never,
        },
        git(&["git", "rev-parse"]),
        git(&["git", "ls-files"]),
    ];

    /// Moved from `atrium-protocol` with the table.
    #[test]
    fn home_readonly_commands_invariants_and_rev4_parity() {
        use std::collections::HashSet;

        assert_eq!(
            HOME_READONLY_COMMANDS.len(),
            24,
            "15 HomeReadOnly tools + 2 Search tools (rg, grep) + 7 git subcommands"
        );
        let mut seen: HashSet<&[&str]> = HashSet::new();
        for entry in HOME_READONLY_COMMANDS {
            assert!(!entry.prefix.is_empty(), "prefix must be non-empty");
            assert!(
                seen.insert(entry.prefix),
                "duplicate prefix: {:?}",
                entry.prefix
            );
            for &word in entry.prefix {
                assert!(!word.is_empty());
                assert_eq!(word, word.to_ascii_lowercase());
            }
            for &flag in entry.forbidden {
                assert!(flag.starts_with('-'), "{flag:?} on {:?}", entry.prefix);
            }
            if entry.prefix.first() == Some(&"git") {
                assert_eq!(entry.prefix.len(), 2);
                assert_eq!(entry.forbidden, GIT_FORBIDDEN);
                assert_eq!(entry.recursion, Recursion::Never);
            }
        }
        let expected: &[&[&str]] = &[
            &["ls"],
            &["pwd"],
            &["cat"],
            &["head"],
            &["tail"],
            &["wc"],
            &["file"],
            &["stat"],
            &["du"],
            &["df"],
            &["which"],
            &["uname"],
            &["date"],
            &["whoami"],
            &["tree"],
            &["rg"],
            &["grep"],
            &["git", "status"],
            &["git", "log"],
            &["git", "diff"],
            &["git", "show"],
            &["git", "branch"],
            &["git", "rev-parse"],
            &["git", "ls-files"],
        ];
        let actual: Vec<&[&str]> = HOME_READONLY_COMMANDS.iter().map(|e| e.prefix).collect();
        assert_eq!(actual, expected);
    }
}
