//! Unit tests of the restored `dev` matching (D-178). Expectations come from
//! `dev`'s code at `5c4d154f` (the decoders), and from §2, §8 and §10 for
//! the pass as a whole.

use atrium_protocol::agent::ToolKind;

use super::*;
use crate::policy::model::{ComputeBudget, FoldRules, PartOutcome, ProtectedSet};

fn protected() -> ProtectedSet {
    ProtectedSet {
        home: b"/h/u".to_vec(),
        cwd: b"/h/u".to_vec(),
        atrium_data_paths: vec![b"/h/u/.local/share/atrium".to_vec()],
        folds: FoldRules::REV4,
        ..ProtectedSet::default()
    }
}

fn hits_with(line: &str, budget: &mut ComputeBudget) -> (Vec<&'static str>, bool) {
    let mut out = vec![];
    let r = check_command(
        &[line.to_string()],
        &[],
        b"/h/u",
        ToolKind::Execute,
        &protected(),
        &Hooks::default(),
        budget,
        &mut out,
    );
    let ids = out
        .iter()
        .filter_map(|p| match &p.outcome {
            PartOutcome::HardDenyHit(h) => h.hard_deny_id,
            _ => None,
        })
        .collect();
    (ids, r.is_err())
}

fn hits(line: &str) -> Vec<&'static str> {
    let mut b = ComputeBudget::with_default_limits();
    hits_with(line, &mut b).0
}

fn budget() -> ComputeBudget {
    ComputeBudget::with_default_limits()
}

#[test]
fn unescape_decodes_like_dev() {
    let mut m = budget();
    let mut out = String::new();
    assert!(shell::unescape_to("a\\x41\\0101", true, &mut out, &mut m));
    assert_eq!(out, "aAA");
    let mut out = String::new();
    // `\c` stops the output
    assert!(!shell::unescape_to("ab\\cde", true, &mut out, &mut m));
    assert_eq!(out, "ab");
}

#[test]
fn printf_formats_like_dev() {
    let mut m = budget();
    let args = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    // the format is reused while arguments remain
    assert_eq!(
        shell::format_printf("%s-%s\\n", &args, true, &mut m),
        "a-b\nc-\n"
    );
    let args = vec!["ab".to_string()];
    assert_eq!(shell::format_printf("%5s", &args, true, &mut m), "   ab");
}

#[test]
fn echo_printf_and_yes_texts_like_dev() {
    let mut m = budget();
    let mut texts = vec![];
    let eff: Vec<String> = ["echo", "-e", "a\\nb"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    shell::echo_printf_texts(&eff, &mut texts, &mut m);
    assert!(texts.iter().any(|t| t == "a\nb"));
    assert!(texts.iter().any(|t| t == "a\\nb"));
    let mut texts = vec![];
    shell::echo_printf_texts(&["yes".to_string()], &mut texts, &mut m);
    assert_eq!(texts, vec!["y".to_string()]);
}

#[test]
fn command_words_and_payloads_hit() {
    // §10 rows 3 and 4; `dev`'s payload readings (review 1, finding 2)
    assert_eq!(hits("sudo id"), vec!["privilege-escalation"]);
    assert_eq!(hits("SUDO id"), vec!["privilege-escalation"]);
    assert_eq!(hits("/usr/bin/Sudo id"), vec!["privilege-escalation"]);
    assert_eq!(
        hits("sh -c 'X=\"$1\" sudo id' _ foo"),
        vec!["privilege-escalation"]
    );
    assert_eq!(
        hits("echo 'rm -rf ~' | sh"),
        vec!["recursive-delete-outside-cwd"]
    );
    assert_eq!(
        hits("script -t0 rm -rf ~/"),
        vec!["recursive-delete-outside-cwd"]
    );
    assert_eq!(hits("cat ~/.ssh/id_rsa"), vec!["credential-read"]);
}

#[test]
fn ordinary_lines_keep_devs_miss() {
    // review 2, finding 2: `-c` code isn't stdin, a substituted program word
    // is read as the program it names, and `&&` moves the directory
    assert!(hits("curl -s https://example.com/x | bash -o errexit -c 'jq .'").is_empty());
    assert!(hits("curl -s https://example.com/data.json | $(brew --prefix)/bin/jq .").is_empty());
    assert!(hits("cd proj && cat .npmrc").is_empty());
    assert!(hits("git diff HEAD~1").is_empty());
    // review 2, finding 7: `dev` reads `git` as a possible writer
    // (`MaybeWrite`), and `~/.ssh/config` is readable to anything but a
    // known writer
    assert!(hits("git diff --no-index ~/.ssh/config x").is_empty());
    assert!(hits("cat ~/.ssh/config").is_empty());
    assert_eq!(hits("cp x ~/.ssh/config"), vec!["credential-read"]);
    // after `;` the `cd` may have failed: `dev`'s cwd union (review 2, 9)
    assert_eq!(hits("cd proj; cat .npmrc"), vec!["credential-read"]);
}

#[test]
fn non_ascii_input_never_panics() {
    // review 2, finding 1
    for line in [
        "echo 'a\u{200b}",
        "echo \"a\u{200b}",
        "echo `本",
        "echo $(本",
        "echo \\é | cat",
        "cat -é日本 ~/x",
        "env -Sé 'sudo id'",
        "script -t本 sudo id",
    ] {
        let _ = hits(line);
    }
}

#[test]
fn exhaustion_never_creates_a_hit() {
    // §8: with every budget, a hit is either `dev`'s or absent, and a spent
    // budget is reported
    let line = "echo 'rm -rf ~' | sh";
    let full = hits(line);
    for units in [0u64, 1, 10, 100, 1_000, 10_000] {
        let mut b = ComputeBudget::new(units, 1 << 20);
        let (ids, exhausted) = hits_with(line, &mut b);
        assert!(ids.iter().all(|id| full.contains(id)), "{units}: {ids:?}");
        if ids.is_empty() && !full.is_empty() {
            assert!(exhausted, "{units}: a miss without exhaustion");
        }
    }
}

#[test]
fn mcp_strings_are_read_only_when_path_like() {
    // review 2, finding 5: `dev` read only `path_like` strings (deny.rs:296)
    let mut m = budget();
    let mut out = vec![];
    check_path_strings(
        &["put your token in ~/.npmrc"],
        ToolKind::Mcp,
        &protected(),
        &mut m,
        &mut out,
    )
    .unwrap();
    assert!(out.is_empty());
    check_path_strings(&["~/.npmrc"], ToolKind::Mcp, &protected(), &mut m, &mut out).unwrap();
    assert_eq!(out.len(), 1);
}

/// Review 3, finding 9: a `Vec`'s slots and a `String`'s buffer are charged
/// before they are allocated. 100 words need 100 `String` slots (at least
/// 2,400 bytes) before their buffers, so a 500-byte allocation budget runs
/// out and the words aren't all made.
#[test]
fn vec_and_string_growth_is_charged_first() {
    let mut m = ComputeBudget::new(1 << 20, 500);
    let words = deny::raw_words(&"x ".repeat(100), &mut m);
    assert!(m.is_exhausted());
    assert!(words.len() < 100, "{}", words.len());
    let mut m = budget();
    assert_eq!(deny::raw_words(&"x ".repeat(100), &mut m).len(), 100);
}

/// Review 3, findings 2 and 3, at the pass's level: the hooks the exact
/// model gives keep a pattern operand and a quoted `?` out of `dev`'s path
/// matching, and nothing else.
#[test]
fn hooks_drop_non_path_operands_and_quoted_globs() {
    let run = |line: &str, hooks: &Hooks| {
        let mut m = budget();
        let mut out = vec![];
        let _ = check_command(
            &[line.to_string()],
            &[],
            b"/h/u",
            ToolKind::Execute,
            &protected(),
            hooks,
            &mut m,
            &mut out,
        );
        out.len()
    };
    let mut hooks = Hooks::default();
    assert_eq!(run("grep .npmrc README.md", &hooks), 1, "dev's reading");
    hooks
        .non_path
        .insert(("grep".to_string(), ".npmrc".to_string()));
    assert_eq!(run("grep .npmrc README.md", &hooks), 0);
    assert_eq!(run("cat .npmrc", &hooks), 1, "only grep's pattern");
    let mut hooks = Hooks::default();
    assert_eq!(run("cat '.npmr?'", &hooks), 1, "dev read the glob");
    hooks.quoted_literal.insert(".npmr?".to_string());
    assert_eq!(run("cat '.npmr?'", &hooks), 0);
}

#[test]
fn search_filters_hit_by_probe() {
    // §2's footnote: `Search(paths=["~/.aws"], glob="credentia?s")` is a hit
    let mut m = budget();
    let mut out = vec![];
    check_search(
        &["~/.aws".to_string()],
        "credentia?s",
        true,
        ToolKind::Search,
        &protected(),
        &mut m,
        &mut out,
    )
    .unwrap();
    assert_eq!(out.len(), 1);
}
