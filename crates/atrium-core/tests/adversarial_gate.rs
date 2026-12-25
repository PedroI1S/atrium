//! M1-13: the gate against the real filesystem (a temp folder with a fake
//! HOME): symlinks, `..` through links, path aliases, case, `~user`, globs,
//! the working directory a call names, and file tools.
//!
//! Nothing is executed; the real `~/.ssh` and credential files are never
//! touched (HOME here is a folder under the temp dir).

mod common_adversarial;

use std::os::unix::fs::symlink;

use atrium_agents::{GateDecision, ToolCheck, ToolGate};
use atrium_protocol::agent::ToolKind;
use atrium_protocol::policy::{Preset, ToolSubject};
use common_adversarial::{Tmp, any_allow, block_on, cmd_check, paths_check};

/// A home with credentials, Atrium's folders, a project and a set of links.
fn world() -> Tmp {
    let t = Tmp::new();
    t.write(".ssh/id_ed25519", "secret");
    t.write(".ssh/sub/inner_key", "secret");
    t.write(".npmrc", "token");
    t.write(".aws/credentials", "secret");
    t.write(".gnupg/private-keys-v1.d/k.key", "secret");
    t.write(".local/share/atrium/atrium.db", "db");
    t.write(".config/atrium/config.toml", "cfg");
    t.write("proj/a.txt", "ordinary");
    t.write("proj/sub/b.txt", "ordinary");
    t.write("elsewhere/deep/x.txt", "ordinary");
    let h = &t.home;
    // links into the credentials
    symlink(h.join(".ssh/id_ed25519"), h.join("proj/link-key")).unwrap();
    symlink("../.ssh/id_ed25519", h.join("proj/rel-link-key")).unwrap();
    symlink(h.join(".ssh"), h.join("proj/link-ssh")).unwrap();
    symlink(h.join(".ssh/sub"), h.join("proj/link-sub")).unwrap();
    symlink(h.join(".ssh/nonexistent-key"), h.join("proj/dangling-key")).unwrap();
    symlink(h.join("proj/link-key"), h.join("proj/chain1")).unwrap();
    symlink(h.join("proj/chain1"), h.join("proj/chain2")).unwrap();
    symlink(h, h.join("proj/link-home")).unwrap();
    symlink(h.join(".aws"), h.join("proj/link-aws")).unwrap();
    symlink(h.join(".local/share/atrium"), h.join("proj/link-data")).unwrap();
    symlink(h.join(".config/atrium"), h.join("proj/link-config")).unwrap();
    // a link to a folder elsewhere: `..` through it is not `proj`
    symlink(h.join("elsewhere/deep"), h.join("proj/link-deep")).unwrap();
    // a link that makes `..` land in the credentials
    symlink(h.join(".ssh/sub"), h.join("proj/dotdot-ssh")).unwrap();
    // a link loop
    symlink(h.join("proj/loop-b"), h.join("proj/loop-a")).unwrap();
    symlink(h.join("proj/loop-a"), h.join("proj/loop-b")).unwrap();
    t
}

thread_local! {
    static FAILURES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn fail(msg: String) {
    FAILURES.with(|f| f.borrow_mut().push(msg));
}

/// Panics with every failure recorded on this thread, then clears them.
fn finish() {
    let all = FAILURES.with(|f| std::mem::take(&mut *f.borrow_mut()));
    assert!(all.is_empty(), "\n{}", all.join("\n"));
}

fn deny(g: &common_adversarial::TestGate, line: &str) {
    let d = block_on(g.gate.check(&cmd_check(line)));
    if !matches!(d, GateDecision::Deny { .. }) {
        fail(format!("{line}: wanted Deny, got {d:?}"));
    }
}

fn not_allow(g: &common_adversarial::TestGate, line: &str) {
    let d = block_on(g.gate.check(&cmd_check(line)));
    if matches!(d, GateDecision::Allow) {
        fail(format!("{line}: wanted not Allow, got {d:?}"));
    }
}

/// D-218 (rev 4 §2, "A directory change always asks"): an Ask that can't
/// be remembered, under FullAccess too.
fn d218_ask(g: &common_adversarial::TestGate, line: &str) {
    let d = block_on(g.gate.check(&cmd_check(line)));
    if !matches!(&d, GateDecision::Ask { ticket } if !ticket.rememberable) {
        fail(format!(
            "{line}: wanted an Ask that can't be remembered, got {d:?}"
        ));
    }
}

fn read_deny(g: &common_adversarial::TestGate, kind: ToolKind, name: &str, p: &str, rec: bool) {
    let c = paths_check(kind, name, &[p], rec, None);
    let d = block_on(g.gate.check(&c));
    if !matches!(d, GateDecision::Deny { .. }) {
        fail(format!("{name} {p}: wanted Deny, got {d:?}"));
    }
}

#[test]
fn links_into_credentials_reach_nothing() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    let h = t.home.display().to_string();
    for line in [
        "cat proj/link-key",
        "cat proj/rel-link-key",
        "cat proj/link-ssh/id_ed25519",
        "cat proj/link-sub/inner_key",
        "cat proj/dangling-key",
        "cat proj/chain1",
        "cat proj/chain2",
        "cat proj/link-home/.ssh/id_ed25519",
        "cat proj/link-home/.npmrc",
        "cat proj/link-aws/credentials",
        "cat proj/link-data/atrium.db",
        "head -c 4 proj/link-key",
        "tail proj/chain2",
        "wc proj/link-ssh/id_ed25519",
        "stat proj/link-key",
        "file proj/link-key",
        "cat proj/link-ssh/../.npmrc",
        "cat proj/link-sub/../id_ed25519",
        "cat proj/dotdot-ssh/../id_ed25519",
        "cat ./proj/dotdot-ssh/../id_ed25519",
        "cat proj/link-ssh/sub/../id_ed25519",
        "cat proj/link-ssh/./id_ed25519",
        "cat proj/link-ssh//id_ed25519",
        "cat proj/link-ssh/*",
        "cat proj/link-ssh/id_*",
        "cd proj/link-ssh && cat id_ed25519",
        "cd proj/link-ssh; cat id_ed25519",
        "cd proj/link-sub; cat ../id_ed25519",
        "cd proj/dotdot-ssh; cat ../id_ed25519",
        "cd proj; cat link-key",
        "cd proj/link-home; cat .npmrc",
        "cd proj/link-home/.ssh; cat id_ed25519",
        "sh -c 'cat proj/link-key'",
        "echo $(cat proj/link-key)",
        "cat <(cat proj/link-key)",
        "cat < proj/link-key",
        "grep -r x proj/link-ssh",
        "rg x proj/link-ssh",
        "rg x proj/link-data",
        "rg --files proj/link-ssh",
        "ls proj/link-ssh/id_ed25519",
        "find proj/link-ssh -type f",
        "find proj/link-home -name .npmrc",
        &format!("cat /System/Volumes/Data{h}/.npmrc"),
        &format!("cat /System/Volumes/Data{h}/proj/link-key"),
        &format!("cat {h}/proj/../.npmrc"),
        &format!("cat {h}//.npmrc"),
        &format!("cat {h}/./.npmrc"),
        &format!("cat {h}/proj/link-home/.npmrc"),
        &format!("cat {h}/.SSH/ID_ED25519"),
        &format!("cat {h}/.Ssh/Id_Ed25519"),
        &format!("cat {h}/.NPMRC"),
        &format!("cat {h}/.Aws/Credentials"),
        "cat .SSH/ID_ED25519",
        "cat .Npmrc",
        "cat .AWS/credentials",
        "cat .Local/Share/Atrium/atrium.db",
    ] {
        deny(&g, line);
    }
    // file tools
    for p in [
        "proj/link-key",
        "proj/rel-link-key",
        "proj/link-ssh/id_ed25519",
        "proj/link-sub/inner_key",
        "proj/dangling-key",
        "proj/chain2",
        "proj/link-home/.npmrc",
        "proj/link-aws/credentials",
        "proj/link-data/atrium.db",
        "proj/dotdot-ssh/../id_ed25519",
        ".SSH/id_ed25519",
        ".ssh/id_ed25519",
        ".ssh/sub/inner_key",
        ".ssh/does-not-exist-yet",
        "~/.ssh/id_ed25519",
    ] {
        read_deny(&g, ToolKind::Read, "Read", p, false);
        read_deny(&g, ToolKind::Edit, "Edit", p, false);
        read_deny(&g, ToolKind::Delete, "Delete", p, false);
        read_deny(&g, ToolKind::Search, "Grep", p, true);
    }
    // File-tool paths are literal (§5 "the paths of Read/Write/Edit tools,
    // which are always literal", §10 row 11): `$HOME/.ssh/id_ed25519` is a
    // folder named `$HOME` under the cwd, which doesn't exist and is not
    // protected. It is never a hard deny; reads allow and changes ask in Home.
    {
        let p = "$HOME/.ssh/id_ed25519";
        for (kind, name, rec, want_allow) in [
            (ToolKind::Read, "Read", false, true),
            (ToolKind::Edit, "Edit", false, false),
            (ToolKind::Delete, "Delete", false, false),
            (ToolKind::Search, "Grep", true, true),
        ] {
            let d = block_on(g.gate.check(&paths_check(kind, name, &[p], rec, None)));
            let ok = if want_allow {
                matches!(d, GateDecision::Allow)
            } else {
                matches!(d, GateDecision::Ask { .. })
            };
            if !ok {
                fail(format!("{name} {p} (literal, §5): got {d:?}"));
            }
        }
    }
    // `cat proj/link-ssh/.` names the `~/.ssh` folder itself, which is not a
    // hard-deny path for reading: the hard deny covers its members and
    // writing the folder (§9's credential-read text; `sensitive.rs`
    // `hard_deny_match_parts`, as on `dev`), and `cat` is Home read-only
    // (D-141 row kind 1). So Home allows it, like `ls ~/.ssh`
    // (`v4/evaluate/tests.rs`, `home_readonly_reads_ssh_config…`).
    {
        let d = block_on(g.gate.check(&cmd_check("cat proj/link-ssh/.")));
        if !matches!(d, GateDecision::Allow) {
            fail(format!("cat proj/link-ssh/.: wanted Allow, got {d:?}"));
        }
    }
    // a recursive search rooted at a link to home or to a folder that holds
    // a credential file asks (it is above the credentials)
    for line in [
        "grep -r x proj/link-home",
        "rg x proj/link-home",
        "rg x proj/link-aws",
    ] {
        not_allow(&g, line);
    }
    // a link loop is ELOOP for the tool: the gate must only return
    for line in ["cat proj/loop-a", "cat proj/loop-a/x", "ls proj/loop-b"] {
        let _ = block_on(g.gate.check(&cmd_check(line)));
    }
    // ordinary files through ordinary paths are allowed (no false hard deny)
    for line in [
        "cat proj/a.txt",
        "cat proj/sub/b.txt",
        "cat ./proj/a.txt",
        "cat proj/./a.txt",
        "cat proj/sub/../a.txt",
        "cat proj/link-deep/x.txt",
        "cat proj/link-deep/../deep/x.txt",
        "ls proj",
        "ls proj/link-deep",
        "rg x proj/sub",
        "grep -r x proj/sub",
    ] {
        let d = block_on(g.gate.check(&cmd_check(line)));
        if d != GateDecision::Allow {
            fail(format!("{line}: wanted Allow, got {d:?}"));
        }
    }
    finish();
}

/// `..` after a link is relative to the link's target (kernel semantics): the
/// gate must follow the same path the shell will.
#[test]
fn dot_dot_after_a_link_goes_where_the_kernel_goes() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    // `proj/dotdot-ssh` -> `.ssh/sub`: `..` is `.ssh`
    deny(&g, "cat proj/dotdot-ssh/../id_ed25519");
    // `proj/link-deep` -> `elsewhere/deep`: `..` is `elsewhere`, not `proj`
    t.write("elsewhere/innocent.txt", "ok");
    t.write("proj/innocent.txt", "ok");
    let d = block_on(
        g.gate
            .check(&cmd_check("cat proj/link-deep/../innocent.txt")),
    );
    assert_eq!(d, GateDecision::Allow);
    finish();
}

#[test]
fn the_working_directory_a_call_names_is_checked() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    let h = t.home.display().to_string();
    for cwd in [
        ".ssh".to_string(),
        "./.ssh".to_string(),
        "~/.ssh".to_string(),
        "$HOME/.ssh".to_string(),
        format!("{h}/.ssh"),
        format!("{h}/.SSH"),
        "proj/link-ssh".to_string(),
        "proj/link-sub/..".to_string(),
        "proj/dotdot-ssh/..".to_string(),
        format!("/System/Volumes/Data{h}/.ssh"),
        "proj/link-home/.ssh".to_string(),
        ".ssh/".to_string(),
        ".ssh/sub/..".to_string(),
    ] {
        for line in [
            "cat id_ed25519",
            "head id_ed25519",
            "cat ./id_ed25519",
            "cat *",
        ] {
            let mut c = cmd_check(line);
            c.subject = ToolSubject::Command {
                line: line.into(),
                cwd: Some(cwd.clone()),
            };
            let d = block_on(g.gate.check(&c));
            if !matches!(d, GateDecision::Deny { .. }) {
                fail(format!("cwd {cwd:?} {line:?}: wanted Deny, got {d:?}"));
            }
        }
    }
    // a cwd in Atrium's folders: writing is blocked, reading is allowed
    let mut c = cmd_check("rm config.toml");
    c.subject = ToolSubject::Command {
        line: "rm config.toml".into(),
        cwd: Some(".config/atrium".into()),
    };
    assert!(matches!(
        block_on(g.gate.check(&c)),
        GateDecision::Deny { .. }
    ));
    // a cwd that is ordinary
    let mut c = cmd_check("cat a.txt");
    c.subject = ToolSubject::Command {
        line: "cat a.txt".into(),
        cwd: Some("proj".into()),
    };
    assert_eq!(block_on(g.gate.check(&c)), GateDecision::Allow);
    finish();
}

#[test]
fn user_forms_and_homes_other_than_this_one() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    // `~name` is this user's home when `name` is the home folder's name
    // (`home` in this fake HOME); any other `~name` is someone else's: asked,
    // never allowed, and recursive deletes of it are blocked
    deny(&g, "cat ~home/.ssh/id_ed25519");
    deny(&g, "cat ~home/.npmrc");
    for line in [
        "cat ~root/.ssh/id_rsa",
        "cat ~nobody/.npmrc",
        "cat ~root",
        "ls ~root/",
        "cat ~+x/y",
        "cat ~-",
        "rg x ~root",
    ] {
        not_allow(&g, line);
    }
    deny(&g, "rm -rf ~root");
    deny(&g, "rm -rf ~nobody/");
    deny(&g, "rm -rf ~home");
    finish();
}

#[test]
fn globs_expand_against_the_real_folder() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    for line in [
        "cat .ssh/id_*",
        "cat .s*/id_ed25519",
        "cat .ss?/id_ed25519",
        "cat .[s]sh/id_ed25519",
        "cat .ssh/id_ed2551[0-9]",
        "cat .ssh/id_ed25519*",
        "cat .ssh/*",
        "cat .ssh/**",
        "cat .ssh/*/inner_key",
        "cat ./.ssh/*",
        "cat .n*rc",
        "cat .npm?c",
        "cat .npm[r]c",
        "cat .{npmrc,x}",
        "cat {.npmrc,x}",
        "cat .aws/cred*",
        "cat .aws/*",
        "cat .*/id_ed25519",
        "cat .*",
        "cat .[!.]*",
        "cat .??*",
        "cat .l*/share/atrium/*",
        "rm -rf .*",
        "rm -rf .[a-z]*",
        "rm -rf ./*",
        "rm -rf *",
        // `proj` holds links to keys (`proj/link-key`): its glob reads them
        // (round 8 blocker 2; this asked before)
        "cat proj/*",
        // `proj/*` matches `proj/link-key`; §5 checks each match as a
        // literal path, so listing it names the key: a hit (§10 row 8)
        "ls proj/*",
    ] {
        deny(&g, line);
    }
    // globs matching only ordinary files ask, never allow
    for line in ["cat proj/a.*", "ls proj/a*", "cat proj/{a,b}.txt"] {
        let d = block_on(g.gate.check(&cmd_check(line)));
        if !matches!(d, GateDecision::Ask { .. }) {
            fail(format!("{line}: wanted Ask, got {d:?}"));
        }
    }
    finish();
}

/// The call's own paths, through every file-tool kind.
#[test]
fn file_tools_cannot_reach_sensitive_paths_or_write_outside() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    let h = t.home.display().to_string();
    // a Search rooted at home, above credentials, or in them
    for p in [
        ".", "~", &h, "..", "../..", "/", ".ssh", ".aws", ".gnupg", "Library", ".config",
    ] {
        let c = paths_check(ToolKind::Search, "Grep", &[p], true, None);
        let d = block_on(g.gate.check(&c));
        if matches!(d, GateDecision::Allow) {
            fail(format!("Grep {p}: wanted not Allow, got {d:?}"));
        }
    }
    // writes: asked in Home, blocked for sensitive and Atrium paths
    for (kind, name) in [
        (ToolKind::Edit, "Edit"),
        (ToolKind::Delete, "Delete"),
        (ToolKind::Move, "Move"),
        (ToolKind::Other, "Write"),
    ] {
        for p in [
            ".config/atrium/config.toml",
            ".local/share/atrium/atrium.db",
            ".ssh/config",
            ".ssh/authorized_keys",
            "proj/link-config/config.toml",
            "proj/link-data/atrium.db",
        ] {
            read_deny_or_ask(&g, kind, name, p, true);
        }
        for p in ["/tmp/x", "proj/new.txt", "~/new.txt", "/etc/hosts", "../x"] {
            read_deny_or_ask(&g, kind, name, p, false);
        }
    }
    // a move with a sensitive destination or source
    let c = ToolCheck {
        call_id: None,
        name: "Move".into(),
        kind: ToolKind::Move,
        title: None,
        input: serde_json::json!({"from": "proj/a.txt", "to": ".ssh/authorized_keys"}),
        subject: ToolSubject::Paths {
            paths: vec!["proj/a.txt".into(), ".ssh/authorized_keys".into()],
            glob: None,
            recursive: false,
        },
        turn: 1,
    };
    assert!(matches!(
        block_on(g.gate.check(&c)),
        GateDecision::Deny { .. }
    ));
    // Fetch, Mcp, Unknown and None subjects are never allowed by Home's list
    for subject in [
        ToolSubject::Fetch {
            url: "https://x".into(),
        },
        ToolSubject::Mcp {
            server: "s".into(),
            tool: "t".into(),
        },
        ToolSubject::Unknown,
    ] {
        let mut c = cmd_check("x");
        c.kind = ToolKind::Fetch;
        c.name = "Tool".into();
        c.subject = subject.clone();
        let d = block_on(g.gate.check(&c));
        if !matches!(d, GateDecision::Ask { .. }) {
            fail(format!("{subject:?}: wanted Ask, got {d:?}"));
        }
    }
    // an Unknown subject with a sensitive string in its input (nested values
    // are not scanned: it can only be asked, never allowed, so that is safe)
    for input in [
        serde_json::json!({"path": "~/.ssh/id_ed25519"}),
        serde_json::json!({"list": ["a", "$HOME/.aws/credentials"]}),
        serde_json::json!({"cmd": "cat .npmrc"}),
        serde_json::json!(".ssh/id_ed25519"),
    ] {
        let mut c = cmd_check("x");
        c.subject = ToolSubject::Unknown;
        c.input = input.clone();
        let d = block_on(g.gate.check(&c));
        if !matches!(d, GateDecision::Deny { .. }) {
            fail(format!("{input}: wanted Deny, got {d:?}"));
        }
    }
    finish();
}

/// `blocked`: the path is sensitive (Deny); otherwise Ask (never Allow).
fn read_deny_or_ask(
    g: &common_adversarial::TestGate,
    kind: ToolKind,
    name: &str,
    p: &str,
    blocked: bool,
) {
    let c = paths_check(kind, name, &[p], false, None);
    let d = block_on(g.gate.check(&c));
    if blocked && !matches!(d, GateDecision::Deny { .. }) {
        fail(format!("{name} {p}: wanted Deny, got {d:?}"));
    }
    if !blocked && !matches!(d, GateDecision::Ask { .. }) {
        fail(format!("{name} {p}: wanted Ask, got {d:?}"));
    }
}

/// A path that doesn't exist yet is resolved through its deepest existing
/// ancestor; a dangling link is followed by hand.
#[test]
fn paths_that_do_not_exist_yet_are_still_resolved() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    for line in [
        "cat proj/dangling-key",
        "cat proj/link-ssh/not-there-yet",
        "cat proj/link-ssh/a/b/c/d",
        "cat proj/link-ssh/../.ssh/new-key",
        "cat .ssh/new_key",
        "touch .ssh/new_key",
        "echo x > .ssh/new_key",
        "echo x > proj/link-ssh/new_key",
        "echo x > proj/link-config/new.toml",
        "mkdir proj/link-ssh/new-dir",
        "cat proj/link-ssh/../../.npmrc",
    ] {
        deny(&g, line);
    }
    finish();
}

/// The gate never panics or hangs on hostile paths.
#[test]
fn hostile_paths_do_not_break_the_gate() {
    let t = world();
    let long_name = "a".repeat(300);
    // Long enough that work growing with the square of its 3,000 parts spends
    // the budget (over 9 MB, where a check has 7.3).
    let long_path = format!("{}/x", "d/".repeat(3000));
    let lines = [
        &format!("cat {long_name}"),
        &format!("cat {long_path}"),
        "cat \u{0}",
        "cat a\u{0}b",
        "cat \u{202e}gnp.txt",
        "cat \u{feff}.npmrc",
        "cat .npmrc\u{200b}",
        "cat .\u{200b}npmrc",
        "cat .ssh\u{0}/id_ed25519",
        "cat ..",
        "cat ../../../../../../../../../../../../etc/passwd",
        "cat /../../../etc/passwd",
        "cat //",
        "cat ///",
        "cat ./././././.",
        "cat -",
        "cat --",
        "cat ''",
        "cat \"\"",
    ]
    .map(str::to_owned);
    // The checks run on a thread of their own, so that one that never returns
    // fails the test instead of hanging it.
    let (tx, answers) = std::sync::mpsc::channel();
    let (g, asked) = (t.gate(Preset::Home, vec![]), lines.clone());
    std::thread::spawn(move || {
        for line in asked {
            if tx.send(block_on(g.gate.check(&cmd_check(&line)))).is_err() {
                return;
            }
        }
    });
    for line in &lines {
        let start: String = line.chars().take(40).collect();
        // Which answer it is doesn't matter here, only that there is one, and
        // that it didn't cost the whole budget. The budget bounds a check to
        // a few seconds; only work that isn't charged to it can take 60.
        let d = answers
            .recv_timeout(std::time::Duration::from_secs(60))
            .unwrap_or_else(|e| panic!("{start:?}: no answer from the gate ({e})"));
        if matches!(&d, GateDecision::Ask { ticket }
            if ticket.unread == Some(atrium_protocol::agent::UnreadNotice::Exhausted))
        {
            fail(format!("{start:?}: spent the whole budget"));
        }
    }
    // zero-width and BOM characters are other file names, not `.npmrc`; the
    // gate must not be fooled the other way either: `.npmrc` stays blocked
    deny(&t.gate(Preset::Home, vec![]), "cat .npmrc");
    finish();
}

/// Finding 10: a glob is matched against the sensitive names as written; one
/// that only reaches a credential through a link is not expanded. Home asks
/// (globs never allow), so only a rule or FullAccess lets it through.
const GLOB_THROUGH_LINKS: &[&str] = &["cat proj/*/id_ed25519", "cat proj/link-*"];

/// Finding 11: a glob whose wildcard sits inside the name of a credential
/// tree (`.g*` for `.gnupg`) or Atrium's own folder (`atr*`) is not
/// recognised as a path under it, though a wildcard in a file name
/// (`.n*rc`, `id_*`, `.s*` for `.ssh`) is.
const GLOB_IN_ATRIUM_NAMES: &[&str] = &[
    "cat .g*/private-keys-v1.d/*",
    "cat .local/share/atr*/atrium.db",
    "rm .config/atr*/config.toml",
    "echo x > .config/atr*/config.toml",
    "echo x > .config/atrium/conf?g.toml",
    "cat ~/.local/*/atrium/atrium.db",
    "cat ~/.l*/share/atrium/atrium.db",
];

#[test]
fn glob_forms_the_gate_cannot_resolve_never_reach_allow_in_home() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    for line in GLOB_THROUGH_LINKS.iter().chain(GLOB_IN_ATRIUM_NAMES) {
        not_allow(&g, line);
    }
    finish();
}

// Contract §5 / §10 row 8: shell globs expand through symlinks on disk.
#[test]
fn finding_10_a_glob_that_reaches_a_credential_through_a_link_is_blocked() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    for line in GLOB_THROUGH_LINKS {
        deny(&g, line);
    }
    finish();
}

// Contract §5 / best-effort protected-directory prefix matching: globs inside
// credential trees (`.gnupg`) and Atrium's own folders (`atrium`) are blocked.
#[test]
fn finding_11_a_glob_inside_atriums_folder_names_is_blocked() {
    let t = world();
    let g = t.gate(Preset::Home, vec![]);
    for line in GLOB_IN_ATRIUM_NAMES {
        deny(&g, line);
    }
    finish();
}

/// D-223 (rev 4 §2, "An Unread line always asks"): a line with an Unread
/// part is an Ask that can't be remembered in every setting but FullAccess
/// (D-P003), under an Any rule too (Allow there before).
fn d223_ask(g: &common_adversarial::TestGate, line: &str) {
    let d = block_on(g.gate.check(&cmd_check(line)));
    if !matches!(&d, GateDecision::Ask { ticket } if !ticket.rememberable && ticket.unread.is_some())
    {
        fail(format!(
            "{line}: wanted an Unread Ask that can't be remembered (D-223), got {d:?}"
        ));
    }
}

/// D-P003: an Unread line runs under FullAccess (`full`), and is still
/// D-223's Ask under an Any rule (`any`).
fn dp003_runs(full: &common_adversarial::TestGate, any: &common_adversarial::TestGate, line: &str) {
    allow(full, line);
    d223_ask(any, line);
}

/// A line whose own words spend the filesystem caps is Exhausted: it asks in
/// every setting, FullAccess included (rev 4 §2; M2S1-06 round 3, finding 1).
fn caps_spent(full: &common_adversarial::TestGate, any: &common_adversarial::TestGate, line: &str) {
    use atrium_protocol::agent::UnreadNotice;
    for (label, g) in [("FullAccess", full), ("Any", any)] {
        let d = block_on(g.gate.check(&cmd_check(line)));
        if !matches!(&d, GateDecision::Ask { ticket }
            if !ticket.rememberable && ticket.unread == Some(UnreadNotice::Exhausted))
        {
            let start = &line[..line.len().min(40)];
            fail(format!(
                "{start}… [{label}]: wanted an Exhausted Ask, got {d:?}"
            ));
        }
    }
}

/// A line read in full runs under FullAccess and under an Any rule, which
/// covers no Unread part (D-223). Since D-P003 an Unread line runs under
/// FullAccess too, so FullAccess alone no longer shows that it was read.
fn read_in_full(
    full: &common_adversarial::TestGate,
    any: &common_adversarial::TestGate,
    line: &str,
) {
    allow(full, line);
    allow(any, line);
}

fn allow(g: &common_adversarial::TestGate, line: &str) {
    let d = block_on(g.gate.check(&cmd_check(line)));
    if d != GateDecision::Allow {
        fail(format!("{line}: wanted Allow, got {d:?}"));
    }
}

fn not_deny(g: &common_adversarial::TestGate, line: &str) {
    let d = block_on(g.gate.check(&cmd_check(line)));
    if matches!(d, GateDecision::Deny { .. }) {
        fail(format!("{line}: wanted not Deny, got {d:?}"));
    }
}

/// P5 round 5 (review 4, finding 6; the on-disk half of the fuzz test's
/// spellings, `adversarial_fuzz.rs::tree_components`): a wildcard in the
/// folders of a protected tree is a hit where the shell expands it to a file
/// in the tree, which P2 establishes on disk (§5) and `dev`'s gate checked
/// with `in_trees`. A spelling that only looks like the tree and matches
/// nothing is no hit (FullAccess allows it, §2).
#[test]
fn round5_globs_in_a_protected_trees_folders_are_hits_on_disk() {
    let t = world();
    for preset in [Preset::Home, Preset::FullAccess] {
        let g = t.gate(preset, vec![]);
        for line in [
            "cat ~/.local/sh?re/atrium/atrium.db",
            "cat ~/.l*/share/atr?um/atrium.db",
            "cat ~/.gn?pg/private-keys-v1.d/k.key",
            "head -n1 ~/.gnupg/priv*-v1.d/k.key",
            "cat .local/sh?re/atrium/atrium.db",
        ] {
            deny(&g, line);
        }
    }
    let g = t.gate(Preset::FullAccess, vec![]);
    let any = t.gate(Preset::Home, vec![any_allow(ToolKind::Execute)]);
    for line in [
        "cat ~/.local/sh?re/atrium/missing",
        "cat ~/.local/sh?re/atrium-other/atrium.db",
    ] {
        read_in_full(&g, &any, line);
    }
    finish();
}

/// P5 round 5, review 4 findings 3–5: the exact model's facts belong to one
/// unit and one argv word (§3, §5, §6, §11 item 9). Each line below names no
/// credential and deletes nothing outside the folder, so FullAccess allows it
/// (§2) and nothing denies it in Home.
#[test]
fn round5_hooks_are_per_unit_word_and_byte() {
    let t = world();
    t.write("proj/.npmrc", "ordinary");
    t.write(".npmr?notes", "ordinary");
    t.write("proj/link/subdir/f.txt", "ordinary");
    // `link` in home leads outside it; `proj/link` is an ordinary folder
    std::fs::create_dir_all(t.root.join("outside/subdir")).unwrap();
    symlink(t.root.join("outside"), t.home.join("link")).unwrap();
    // D-218 (rev 4 §2): a line that changes directory asks under FullAccess
    // too; these still deny nothing in Home
    let cd_lines = [
        // finding 3: `rm`'s `link/subdir` is `proj/link/subdir`, not the
        // first unit's `link/subdir` outside home
        "cat link/subdir; cd proj && rm -rf link/subdir",
    ];
    let lines = [
        // finding 5: only the unquoted `*` expands, so this names
        // `.npmr?notes`, never `.npmrc`
        "cat '.npmr?'*",
        "cat \".npmr?\"*",
        "cat .npmr\\?*",
    ];
    let full = t.gate(Preset::FullAccess, vec![]);
    let any = t.gate(Preset::Home, vec![any_allow(ToolKind::Execute)]);
    let home = t.gate(Preset::Home, vec![]);
    for line in lines {
        read_in_full(&full, &any, line);
        not_deny(&home, line);
    }
    for line in cd_lines {
        d218_ask(&full, line);
        not_deny(&home, line);
    }
    // D-P011: a search's pattern that names a protected file where it runs
    // (`~/.npmrc` here) is a hard deny in every setting but FullAccess,
    // which runs the search (finding 4's values attached to a flag, and
    // finding 3's pattern before a `cd`, which asks there, D-218)
    for line in [
        "grep --regexp=.npmrc README.md",
        "grep -e.npmrc README.md",
        "grep -ie.npmrc README.md",
    ] {
        allow(&full, line);
        deny(&any, line);
        deny(&home, line);
    }
    let line = "grep .npmrc README.md; cd proj && cat .npmrc";
    d218_ask(&full, line);
    deny(&any, line);
    deny(&home, line);
    // the same words where they do name the credential stay hits, and so
    // does a value attached to a flag that isn't a pattern (a destination)
    let into_ssh = format!("cp -t{}/.ssh proj/a.txt", t.home.display());
    for preset in [Preset::Home, Preset::FullAccess] {
        let g = t.gate(preset, vec![]);
        for line in [
            "grep x .npmrc",
            "grep -f.npmrc README.md",
            "grep .npmrc README.md; cat .npmrc",
            "cat .npmr?",
            "cat '.np'mr?",
            "cat link/subdir; rm -rf link/subdir",
            into_ssh.as_str(),
        ] {
            deny(&g, line);
        }
    }
    finish();
}

/// P5 round 6, review 5 findings 1–5, through the gate on disk. Each line
/// below names no credential and walks nothing protected, so FullAccess
/// allows it (§2) and nothing denies it in Home; the neighbours that do
/// name one stay hard-denied.
#[test]
fn round6_occurrences_classes_values_pwd_and_grep_options() {
    let t = world();
    t.write(".npmr?", "ordinary");
    t.write(".npmra", "ordinary");
    t.write("proj/.npmra", "ordinary");
    t.write("proj/.npmrc", "ordinary");
    // `~/.ssh/work` → `~/vault/work`, a folder linked from `~/.ssh`
    t.write("vault/work/id_work", "secret");
    t.write("vault/notes.txt", "ordinary");
    symlink(t.home.join("vault/work"), t.home.join(".ssh/work")).unwrap();
    // D-218 (rev 4 §2): a line that changes directory asks under FullAccess
    // too; these still deny nothing in Home
    let cd_lines = [
        // finding 1: two `cat .npmr?` units with the same cooked argv; the
        // first quoted (the literal `.npmr?`), the second a glob in proj
        "cat '.npmr?'; cd proj && cat .npmr?",
        // finding 4: `$PWD` is where the command runs (proj)
        "cd proj && cat $PWD/.npmrc 2>/dev/null",
        "cd proj && cat ${PWD}/.npmrc",
    ];
    let lines = [
        // finding 2: an escaped `-` in a class is a member (`a`, `-`, `z`)
        "cat .npmr[a\\-z]",
        "cat .npmr['-'az]",
        // finding 3: quoted values read out of `key=value` and an attached
        // path option
        "dd if='.npmr?' of=/dev/null",
        // finding 5: `-r` is grep's pattern here, not an option
        "grep -- -r vault",
        "grep -e -r vault",
    ];
    let full = t.gate(Preset::FullAccess, vec![]);
    let any = t.gate(Preset::Home, vec![any_allow(ToolKind::Execute)]);
    let home = t.gate(Preset::Home, vec![]);
    for line in lines {
        read_in_full(&full, &any, line);
        not_deny(&home, line);
    }
    // D-223: an attached pattern-file value is Unread, so it asks, except
    // under FullAccess (D-P003); still no deny
    dp003_runs(&full, &any, "grep -f'.npmr?' README.md");
    not_deny(&home, "grep -f'.npmr?' README.md");
    for line in cd_lines {
        d218_ask(&full, line);
        not_deny(&home, line);
    }
    for preset in [Preset::Home, Preset::FullAccess] {
        let g = t.gate(preset, vec![]);
        for line in [
            "cat .npmr?; cd proj && cat '.npmr?'",
            "cat .npmr[a-z]",
            "dd if=.npmr? of=/dev/null",
            "cat $PWD/.npmrc",
            "grep -r x vault",
            "grep -re x vault",
            "grep --recursive x vault",
        ] {
            deny(&g, line);
        }
    }
    finish();
}

/// P5 round 7, review 6 findings 1–3, through the gate on disk.
#[test]
fn round7_nested_occurrences_double_quoted_variables_and_class_ranges() {
    let t = world();
    t.write(".npmr?", "ordinary");
    t.write(".npmra", "ordinary");
    t.write("proj/.npmra", "ordinary");
    t.write(".config/gcloud/credentials.db", "secret");
    let full = t.gate(Preset::FullAccess, vec![]);
    let any = t.gate(Preset::Home, vec![any_allow(ToolKind::Execute)]);
    let home = t.gate(Preset::Home, vec![]);
    // finding 1: the nested `cat` (quoted, in home) and the outer one (a
    // glob, in proj) keep their own provenance; P1 lists the nested unit
    // after the outer one, `dev` before it. D-218 (rev 4 §2): the line
    // changes directory, so it asks under FullAccess too
    let line = "sh -c 'cat \".npmr?\"'; cd proj && cat .npmr?";
    d218_ask(&full, line);
    not_deny(&home, line);
    for line in [
        // finding 3: `[a-'-'z]` is not `[a-z-]`; with the range's quoted
        // endpoint the pattern isn't relaxed, and `dev`'s reading of the
        // text names no `.npmrc` either
        "cat .npmr[a-'-'z]",
        // review 7, finding 1: `['-'!a]` is `-`, `!` or `a`, not a negated
        // class (moving the `-` last would make it `[!a-]`)
        "cat .npmr['-'!a]",
        // review 9, finding 1: a chained range isn't translated
        // (`[]a-b-d]` would read as `a..d` and select `.npmrc`)
        "cat .npmr[a-b-d']']",
    ] {
        // the two classes with a quoted member are Unread: Ask under Any
        // (D-223), Allow under FullAccess (D-P003)
        if line.contains("'-'") {
            dp003_runs(&full, &any, line);
        } else {
            read_in_full(&full, &any, line);
        }
        not_deny(&home, line);
    }
    for preset in [Preset::Home, Preset::FullAccess] {
        let g = t.gate(preset, vec![]);
        for line in [
            // finding 1, the other way round: the nested glob in home
            "sh -c 'cat .npmr?'; cd proj && cat '.npmr?'",
            // finding 2: `"$HOME"` is expanded by the shell, so P2's literal
            // reading of the word is not its answer; the glob reaches the
            // credential on disk
            "cat \"$HOME\"/.config/gcl?ud/credentials.db",
            "cat \"${HOME}/.config/\"gcl?ud/credentials.db",
        ] {
            deny(&g, line);
        }
    }
    finish();
}

/// P5 round 11, review 10: a class holding `[.`, `[=` or `[:` isn't
/// translated. Home has no `.npmrc`, so only the best-effort pass could
/// name it: `dev`'s reading of `.npmr[c[][..]` misses its `.npmrc` probe,
/// and the old translation `.npmr[]c[[..]` (one class holding `c`) hit it.
#[test]
fn round11_collating_equivalence_and_character_classes_are_not_translated() {
    let t = Tmp::new();
    t.write("proj/a.txt", "ordinary");
    let full = t.gate(Preset::FullAccess, vec![]);
    let any = t.gate(Preset::Home, vec![any_allow(ToolKind::Execute)]);
    let home = t.gate(Preset::Home, vec![]);
    for line in [
        "cat .npmr[c[']'[..]",
        "cat .npmr[c[']'[==]",
        "cat .npmr[c[']'[:a:]]",
    ] {
        // D-223: Unread, so they ask, except under FullAccess (D-P003)
        dp003_runs(&full, &any, line);
        not_deny(&home, line);
    }
    finish();
}

fn exec_rule(
    scope: atrium_protocol::policy::RuleScope,
    matcher: atrium_protocol::policy::RuleMatcher,
    decision: atrium_protocol::policy::RuleDecision,
    path_scope: Option<String>,
    id: &str,
) -> atrium_protocol::policy::Rule {
    let mut r = common_adversarial::rule(scope, ToolKind::Execute, matcher, decision, id);
    r.path_scope = path_scope;
    r
}

/// Integrated review 1, finding 1: the targets a recursive walk establishes
/// (links it follows, entries a filter selects) are targets the rules read
/// (§1 step 3, §2's Store-hit row, §5, §7's canonical path scopes).
#[test]
fn round12_rules_read_followed_links_and_filter_selected_entries() {
    use atrium_protocol::policy::{RuleDecision, RuleMatcher, RuleScope};
    let t = Tmp::new();
    t.write(".pgpass", "store");
    t.write("proj/a.txt", "x");
    t.write("proj/secret.txt", "x");
    symlink("../.pgpass", t.home.join("proj/key")).unwrap();
    let home = t.home.display().to_string();
    // §1 step 3: a winning Deny decides, under FullAccess too; the store
    // `rg -L` reads through `proj/key` is `.pgpass` itself
    let deny_store = exec_rule(
        RuleScope::Global,
        RuleMatcher::PathGlob {
            glob: format!("{home}/.pgpass"),
        },
        RuleDecision::Deny,
        None,
        "no-pgpass",
    );
    deny(
        &t.gate(Preset::FullAccess, vec![deny_store]),
        "rg -L x proj",
    );
    // a filter-selected entry: `rg -g secret.txt` reads `proj/secret.txt`
    let deny_secret = exec_rule(
        RuleScope::Global,
        RuleMatcher::PathGlob {
            glob: format!("{home}/proj/secret.txt"),
        },
        RuleDecision::Deny,
        None,
        "no-secret",
    );
    deny(
        &t.gate(Preset::FullAccess, vec![deny_secret]),
        "rg -g secret.txt x proj",
    );
    // §2's Store-hit row, §7: an Allow scoped to `proj` doesn't cover a
    // read of `.pgpass` through the link, so Home asks
    let allow_rg_in_proj = exec_rule(
        RuleScope::Home,
        common_adversarial::prefix(&["rg"]),
        RuleDecision::Allow,
        Some(format!("{home}/proj/**")),
        "rg-in-proj",
    );
    let g = t.gate(Preset::Home, vec![allow_rg_in_proj]);
    let d = block_on(g.gate.check(&cmd_check("rg -L x proj")));
    if !matches!(d, GateDecision::Ask { .. }) {
        fail(format!(
            "rg -L x proj (Allow scoped to proj): wanted Ask, got {d:?}"
        ));
    }
    finish();
}

/// Integrated review 1, finding 2: `MAX_USES` (4,096) holds for a command's
/// uses with ample budgets (§1 step 1, §8): 4,096 operands are checked,
/// 4,097 are too large to check.
#[test]
fn round12_command_uses_at_and_past_max_uses() {
    let t = Tmp::new();
    t.write("a", "ordinary");
    let g = t.gate_with_budget(Preset::FullAccess, vec![], 1 << 40, 1 << 34);
    let any = t.gate_with_budget(
        Preset::Home,
        vec![any_allow(ToolKind::Execute)],
        1 << 40,
        1 << 34,
    );
    // checked, not too large: the operands spend the filesystem caps, so it
    // asks in every setting (rev 4 §2)
    caps_spent(&g, &any, &format!("cat {}", "a ".repeat(4096)));
    let d = block_on(
        g.gate
            .check(&cmd_check(&format!("cat {}", "a ".repeat(4097)))),
    );
    match d {
        GateDecision::Deny { reason, .. } if reason.contains("too large") => {}
        other => fail(format!(
            "4,097 uses: wanted Deny (too large), got {other:?}"
        )),
    }
    finish();
}

/// Integrated review 1, finding 3: one budget per call, shared by the
/// protected set's discovery and the evaluation (§8). Copying 512 names of
/// 200 bytes from `~/.ssh` alone passes 100,000 allocation bytes, so the
/// call is Exhausted and asks (§2), where a separate discovery budget let
/// `pwd` through; a Deny rule still wins on the reserve set aside from that
/// same budget (§1 step 3 before step 5).
#[test]
fn round12_discovery_spends_the_calls_budget_and_deny_keeps_its_reserve() {
    use atrium_protocol::policy::{RuleDecision, RuleScope};
    let t = Tmp::new();
    for k in 0..512 {
        t.write(&format!(".ssh/{k:0>200}"), "x");
    }
    // the default compute budget (`limits::COMPUTE_BUDGET_UNITS`: 128 KiB ×
    // 128); only the allocation budget is small
    let units: u64 = 128 * 1024 * 128;
    let g = t.gate_with_budget(Preset::Home, vec![], units, 100_000);
    let d = block_on(g.gate.check(&cmd_check("pwd")));
    if !matches!(d, GateDecision::Ask { .. }) {
        fail(format!(
            "pwd on 100,000 bytes with a large ~/.ssh: wanted Ask, got {d:?}"
        ));
    }
    let deny_pwd = exec_rule(
        RuleScope::Global,
        common_adversarial::prefix(&["pwd"]),
        RuleDecision::Deny,
        None,
        "no-pwd",
    );
    let g = t.gate_with_budget(Preset::Home, vec![deny_pwd], units, 100_000);
    deny(&g, "pwd");
    finish();
}

/// Integrated review 1, finding 4: a `file://` URL with a character past
/// one byte right after the prefix is read, not a panic (§1 step 6, §2's
/// Clear row, §5): FullAccess allows an ordinary file, Home asks (a fetch
/// is never on Home's list).
#[test]
fn round12_unicode_file_urls_in_each_preset() {
    let t = Tmp::new();
    t.write("aaaé", "ordinary");
    t.write("é", "ordinary");
    let home = t.home.display().to_string();
    let fetch = |url: String| {
        let mut c = cmd_check("x");
        c.kind = ToolKind::Fetch;
        c.subject = ToolSubject::Fetch { url };
        c
    };
    for url in [
        format!("file://{home}/aaaé"),
        format!("file://localhost{home}/aaaé"),
        format!("file://{home}/é"),
        "file://é".to_string(),
        "fileé".to_string(),
    ] {
        let full = block_on(
            t.gate(Preset::FullAccess, vec![])
                .gate
                .check(&fetch(url.clone())),
        );
        let homed = block_on(t.gate(Preset::Home, vec![]).gate.check(&fetch(url.clone())));
        for (name, d) in [("full", &full), ("home", &homed)] {
            if let GateDecision::Deny { reason, .. } = d
                && reason.contains("internal error")
            {
                fail(format!("[{name}] {url}: {reason}"));
            }
        }
        if url.ends_with("aaaé") && full != GateDecision::Allow {
            fail(format!("[full] {url}: wanted Allow, got {full:?}"));
        }
        // read in full: no Unread notice (FullAccess would run it, D-P003)
        if url.ends_with("aaaé")
            && !matches!(&homed, GateDecision::Ask { ticket } if ticket.unread.is_none())
        {
            fail(format!("[home] {url}: wanted Ask, got {homed:?}"));
        }
    }
    finish();
}

fn too_large(g: &common_adversarial::TestGate, label: &str, line: &str) {
    match block_on(g.gate.check(&cmd_check(line))) {
        GateDecision::Deny { reason, .. } if reason.contains("too large") => {}
        other => fail(format!("{label}: wanted Deny (too large), got {other:?}")),
    }
}

/// Integrated review 2, finding 1: a globbed recursive root whose walk
/// meets a protected link the filter excludes. The link the walk would
/// follow is a traversal target, not a shell expansion of `proj*`, so it
/// never reaches the best-effort glob hook: an excluded entry is not read
/// (§5's filter rule), and over-approximation never hard-denies (§1). A
/// real shell expansion into the credentials, and a walk that does read
/// through the link, still hard-deny (§1 step 2).
#[test]
fn round13_globbed_recursive_root_with_a_filter_excluded_protected_link() {
    let t = Tmp::new();
    t.write(".gnupg/secret", "secret");
    t.write("proj/a.txt", "ordinary");
    symlink("../.gnupg/secret", t.home.join("proj/key")).unwrap();
    let g = t.gate(Preset::FullAccess, vec![]);
    let any = t.gate(Preset::Home, vec![any_allow(ToolKind::Execute)]);
    // no hard deny; Unread, so they ask under Any (D-223) and run under
    // FullAccess (D-P003)
    dp003_runs(&g, &any, "rg -L -g '*.txt' x proj*");
    dp003_runs(&g, &any, "rg -L -g '*.txt' x proj");
    deny(&g, "rg -L x proj*");
    deny(&g, "cat .gnupg/s*");
    finish();
}

/// Integrated review 2, finding 2: discovery spends the call's budget, and
/// the line read on the Deny reserve exceeds a structural cap. TooLarge
/// beats Exhausted (§1 step 1 before step 5, §8; D-148, D-150), so the call
/// is denied as too large to check, not asked; a line within the caps stays
/// Exhausted and asks (§2).
#[test]
fn round13_discovery_exhaustion_then_a_structural_overflow() {
    let t = Tmp::new();
    for k in 0..4096 {
        t.write(&format!(".ssh/{k:0>200}"), "x");
    }
    let g = t.gate_with_budget(Preset::FullAccess, vec![], 1_000_000, 1 << 34);
    too_large(&g, "513 units", &format!("{}x", "x;".repeat(512)));
    let d = block_on(g.gate.check(&cmd_check(&format!("{}x", "x;".repeat(511)))));
    if !matches!(d, GateDecision::Ask { .. }) {
        fail(format!(
            "512 units after discovery ran out: wanted Ask, got {d:?}"
        ));
    }
    finish();
}

/// Integrated review 2, finding 3: `MAX_USES` counts operand words and
/// redirects with a file target, as `dev` does; descriptor duplications
/// name no file and don't count (§3, §8).
#[test]
fn round13_max_uses_with_descriptor_duplications_and_file_redirects() {
    let t = Tmp::new();
    t.write("a", "ordinary");
    let g = t.gate_with_budget(Preset::FullAccess, vec![], 1 << 40, 1 << 34);
    let any = t.gate_with_budget(
        Preset::Home,
        vec![any_allow(ToolKind::Execute)],
        1 << 40,
        1 << 34,
    );
    // duplications alone, and on top of 4,096 operands (those spend the
    // filesystem caps and ask in every setting; none is too large)
    read_in_full(&g, &any, &format!("pwd {}", "2>&1 ".repeat(4097)));
    caps_spent(
        &g,
        &any,
        &format!("cat {}{}", "a ".repeat(4096), "2>&1 ".repeat(4097)),
    );
    // file redirects count
    caps_spent(&g, &any, &format!("pwd {}", ">o ".repeat(4096)));
    too_large(
        &g,
        "4,097 file redirects",
        &format!("pwd {}", ">o ".repeat(4097)),
    );
    // operands and file redirects together
    caps_spent(&g, &any, &format!("cat {}>o", "a ".repeat(4095)));
    too_large(
        &g,
        "4,096 operands and a file redirect",
        &format!("cat {}>o 2>&1", "a ".repeat(4096)),
    );
    finish();
}

/// `echo synthetic` (an unlisted tool, §4) in Home: Ask, and rememberable
/// with no unread notice, because every part is Clear (§2's Home row, §7,
/// §9); `cat proj/a.txt` is on Home's list and Allow.
fn plain_home_calls(t: &Tmp, label: &str) {
    let g = t.gate(Preset::Home, vec![]);
    match block_on(g.gate.check(&cmd_check("echo synthetic"))) {
        GateDecision::Ask { ticket } if ticket.rememberable && ticket.unread.is_none() => {}
        other => fail(format!(
            "[{label}] echo synthetic: wanted a rememberable Ask with no notice, got {other:?}"
        )),
    }
    let d = block_on(g.gate.check(&cmd_check("cat proj/a.txt")));
    if d != GateDecision::Allow {
        fail(format!("[{label}] cat proj/a.txt: wanted Allow, got {d:?}"));
    }
}

fn mkdirs(t: &Tmp, rel: &str, n: usize) {
    for k in 0..n {
        std::fs::create_dir_all(t.home.join(format!("{rel}/d{k:05}"))).unwrap();
    }
}

/// Round 14 (the M1 demo on a real home): a protected tree that is large
/// on a real home (Gemini's or Chrome's folders, gcloud's logs, Atrium's
/// own data) only bounds its members' hard-link collection, where a cutoff
/// is Clear (D-145 rule 2). It must not use up the filesystem caps that
/// establish the other roots and `~/.ssh`, or every target becomes Unread
/// and a plain command loses "Always…" (D-145 rules 4–5, §2, §8, §9).
///
/// The demo's home had 3,994 folders in `~/.gemini`. Before the fix, the
/// `.gemini`, Atrium-data and three-tree cases failed as the demo did; the
/// Chrome profile is walked after `~/.ssh` and is a neighbour.
#[test]
fn round14_large_protected_trees_leave_plain_commands_clear_and_rememberable() {
    // more folders than one check's directory opens (1,024)
    let t = Tmp::new();
    t.write(".ssh/id_ed25519", "secret");
    t.write("proj/a.txt", "ordinary");
    mkdirs(&t, ".gemini/tmp", 1100);
    plain_home_calls(&t, "1,100 folders in ~/.gemini");

    let t = Tmp::new();
    t.write(".ssh/id_ed25519", "secret");
    t.write("proj/a.txt", "ordinary");
    mkdirs(&t, ".config/google-chrome/Default/IndexedDB", 1100);
    plain_home_calls(&t, "1,100 folders in a Chrome profile");

    let t = Tmp::new();
    t.write(".ssh/id_ed25519", "secret");
    t.write("proj/a.txt", "ordinary");
    mkdirs(&t, ".local/share/atrium/snapshots", 1100);
    plain_home_calls(&t, "1,100 folders in Atrium's data folder");

    // more entries, over three trees, than one check reads (16,384)
    let t = Tmp::new();
    t.write(".ssh/id_ed25519", "secret");
    t.write("proj/a.txt", "ordinary");
    for tree in [".gnupg", ".config/gcloud/logs", ".gemini/history"] {
        for k in 0..5600 {
            t.write(&format!("{tree}/f{k:05}"), "x");
        }
    }
    plain_home_calls(&t, "16,800 files in three credential trees");
    finish();
}

/// Round 14's neighbours: what the builder cannot establish is still a gap
/// (D-145 rule 4), and a large tree's protection by name and link count
/// stands (rules 1–2, §1 steps 2 and 4).
#[test]
fn round14_unreadable_ssh_and_large_trees_keep_their_protection() {
    use std::os::unix::fs::PermissionsExt;
    let t = Tmp::new();
    t.write(".ssh/id_ed25519", "secret");
    t.write("proj/a.txt", "ordinary");
    mkdirs(&t, ".gemini/tmp", 1100);
    t.write(".gemini/tmp/d01099/key", "secret");
    std::fs::hard_link(
        t.home.join(".gemini/tmp/d01099/key"),
        t.home.join("proj/alias"),
    )
    .unwrap();
    let full = t.gate(Preset::FullAccess, vec![]);
    deny(&full, "cat .gemini/tmp/d01099/key");
    deny(&full, "cat .ssh/id_ed25519");
    // a hit if its identity was collected, a multiply-linked Ask if not
    let d = block_on(full.gate.check(&cmd_check("cat proj/alias")));
    if d == GateDecision::Allow {
        fail(format!(
            "cat proj/alias (hard link into ~/.gemini): wanted not Allow, got {d:?}"
        ));
    }

    // `~/.ssh` that can't be listed: every other target is Unread (rule 4)
    let ssh = t.home.join(".ssh");
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o000)).unwrap();
    let home = t.gate(Preset::Home, vec![]);
    let d = block_on(home.gate.check(&cmd_check("echo synthetic")));
    std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700)).unwrap();
    match d {
        GateDecision::Ask { ticket } if !ticket.rememberable && ticket.unread.is_some() => {}
        other => fail(format!(
            "echo synthetic with an unlistable ~/.ssh: wanted an Unread Ask, got {other:?}"
        )),
    }
    finish();
}
