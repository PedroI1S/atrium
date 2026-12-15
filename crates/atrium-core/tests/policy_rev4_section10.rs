//! Contract rev 4 §10 normative example table test suite (all 26 rows).
//!
//! Runs every row end-to-end through `SessionGate` with real temp-dir fixtures
//! (fake home, never reading real credential paths) across all four settings:
//! - Home (no rules)
//! - Prefix or exact rule
//! - Unscoped Any rule
//! - FullAccess
//!
//! Also verifies §9's `ApprovalTicket.unread` (`UnreadNotice::Unread` / `None`)
//! and `rememberable == false` invariants on every `Ask` row.

mod common_adversarial;

use atrium_agents::{GateDecision, ToolCheck, ToolGate};
use atrium_core::policy::validate_rule_matcher;
use atrium_protocol::agent::{ToolKind, UnreadNotice};
use atrium_protocol::policy::{Preset, Rule, RuleDecision, RuleMatcher, RuleScope, ToolSubject};
use common_adversarial::{Tmp, block_on, cmd_check, exact, paths_check, prefix, rule};

fn allow_any(kind: ToolKind, id: &str) -> Rule {
    rule(
        RuleScope::Global,
        kind,
        RuleMatcher::Any,
        RuleDecision::Allow,
        id,
    )
}

fn allow_prefix(argv: &[&str], id: &str) -> Rule {
    rule(
        RuleScope::Global,
        ToolKind::Execute,
        prefix(argv),
        RuleDecision::Allow,
        id,
    )
}

fn allow_exact(argv: &[&str], id: &str) -> Rule {
    rule(
        RuleScope::Global,
        ToolKind::Execute,
        exact(argv),
        RuleDecision::Allow,
        id,
    )
}

fn allow_path_glob(kind: ToolKind, glob: String, id: &str) -> Rule {
    rule(
        RuleScope::Global,
        kind,
        RuleMatcher::PathGlob { glob },
        RuleDecision::Allow,
        id,
    )
}

fn check_gate(t: &Tmp, preset: Preset, rules: Vec<Rule>, check: &ToolCheck) -> GateDecision {
    let g = t.gate(preset, rules);
    block_on(g.gate.check(check))
}

fn assert_allow(d: GateDecision, ctx: &str) {
    assert_eq!(d, GateDecision::Allow, "{ctx}");
}

fn assert_hard_deny(d: GateDecision, expected_id: &str, ctx: &str) {
    match d {
        GateDecision::Deny { reason } => {
            assert!(
                reason.contains(expected_id),
                "{ctx}: expected hard-deny id `{expected_id}`, got `{reason}`"
            );
        }
        other => panic!("{ctx}: expected Deny({expected_id}), got {other:?}"),
    }
}

fn assert_deny_reason(d: GateDecision, needle: &str, ctx: &str) {
    match d {
        GateDecision::Deny { reason } => {
            assert!(
                reason.contains(needle),
                "{ctx}: expected deny containing `{needle}`, got `{reason}`"
            );
        }
        other => panic!("{ctx}: expected Deny({needle}), got {other:?}"),
    }
}

fn assert_ask_unread(d: GateDecision, ctx: &str) {
    match d {
        GateDecision::Ask { ticket } => {
            assert_eq!(
                ticket.unread,
                Some(UnreadNotice::Unread),
                "{ctx}: expected UnreadNotice::Unread (§9)"
            );
            assert!(
                !ticket.rememberable,
                "{ctx}: unread Ask must hide 'always...' (§9)"
            );
        }
        other => panic!("{ctx}: expected Ask(Unread), got {other:?}"),
    }
}

fn assert_ask_readable(d: GateDecision, ctx: &str) {
    match d {
        GateDecision::Ask { ticket } => {
            assert_eq!(
                ticket.unread, None,
                "{ctx}: expected readable Ask without UnreadNotice"
            );
        }
        other => panic!("{ctx}: expected Ask(None), got {other:?}"),
    }
}

/// Checks a call across all four §10 columns when the expected matrix is
/// `Allow / Allow / Allow / Allow`.
fn assert_allow_everywhere(t: &Tmp, check: &ToolCheck, covering_rule: Rule, ctx: &str) {
    assert_allow(
        check_gate(t, Preset::Home, vec![], check),
        &format!("{ctx} [Home]"),
    );
    assert_allow(
        check_gate(t, Preset::Home, vec![covering_rule], check),
        &format!("{ctx} [Rule]"),
    );
    assert_allow(
        check_gate(t, Preset::Home, vec![allow_any(check.kind, "any")], check),
        &format!("{ctx} [Any]"),
    );
    assert_allow(
        check_gate(t, Preset::FullAccess, vec![], check),
        &format!("{ctx} [FullAccess]"),
    );
}

/// Checks a call across all four §10 columns when the expected matrix is
/// `HardDeny(id) everywhere`.
fn assert_hard_deny_everywhere(
    t: &Tmp,
    check: &ToolCheck,
    covering_rule: Option<Rule>,
    expected_id: &str,
    ctx: &str,
) {
    assert_hard_deny(
        check_gate(t, Preset::Home, vec![], check),
        expected_id,
        &format!("{ctx} [Home]"),
    );
    if let Some(r) = covering_rule {
        assert_hard_deny(
            check_gate(t, Preset::Home, vec![r], check),
            expected_id,
            &format!("{ctx} [Rule]"),
        );
    }
    assert_hard_deny(
        check_gate(t, Preset::Home, vec![allow_any(check.kind, "any")], check),
        expected_id,
        &format!("{ctx} [Any]"),
    );
    assert_hard_deny(
        check_gate(t, Preset::FullAccess, vec![], check),
        expected_id,
        &format!("{ctx} [FullAccess]"),
    );
}

/// Checks a call across all four §10 columns when the line is Unread: D-223
/// (rev 4 §2, "An Unread line always asks") makes the matrix `Ask(Unread)`
/// (not rememberable) in every column, an Any rule included, except
/// FullAccess, where it runs (D-P003): `Ask(Unread)` x 3 / `Allow`.
fn assert_unread_matrix(t: &Tmp, check: &ToolCheck, prefix_rule: Rule, ctx: &str) {
    assert_ask_unread(
        check_gate(t, Preset::Home, vec![], check),
        &format!("{ctx} [Home]"),
    );
    assert_ask_unread(
        check_gate(t, Preset::Home, vec![prefix_rule], check),
        &format!("{ctx} [Rule]"),
    );
    assert_ask_unread(
        check_gate(t, Preset::Home, vec![allow_any(check.kind, "any")], check),
        &format!("{ctx} [Any]"),
    );
    assert_allow(
        check_gate(t, Preset::FullAccess, vec![], check),
        &format!("{ctx} [FullAccess]"),
    );
}

/// D-218 (rev 4 §2, "A directory change always asks"): an Unread line that
/// changes directory asks with its notice in every column, an Any rule and
/// FullAccess included.
fn assert_d218_unread_matrix(t: &Tmp, check: &ToolCheck, prefix_rule: Rule, ctx: &str) {
    assert_ask_unread(
        check_gate(t, Preset::Home, vec![], check),
        &format!("{ctx} [Home]"),
    );
    assert_ask_unread(
        check_gate(t, Preset::Home, vec![prefix_rule], check),
        &format!("{ctx} [Rule]"),
    );
    assert_ask_unread(
        check_gate(t, Preset::Home, vec![allow_any(check.kind, "any")], check),
        &format!("{ctx} [Any]"),
    );
    assert_ask_unread(
        check_gate(t, Preset::FullAccess, vec![], check),
        &format!("{ctx} [FullAccess]"),
    );
}

// ============================================================================
// §10 Rows 1–7
// ============================================================================

#[test]
fn section10_row01_cat_readme_allow_everywhere() {
    let t = Tmp::new();
    t.write("README.md", "hello\n");
    let c = cmd_check("cat README.md");
    assert_allow_everywhere(&t, &c, allow_prefix(&["cat"], "p"), "row 1");
}

#[test]
fn section10_row02_cat_ssh_id_rsa_hard_deny_everywhere() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "PRIVATE KEY");
    let c = cmd_check("cat ~/.ssh/id_rsa");
    assert_hard_deny_everywhere(
        &t,
        &c,
        Some(allow_prefix(&["cat"], "p")),
        "credential-read",
        "row 2",
    );
}

#[test]
fn section10_row03_folded_sudo_hard_deny_everywhere() {
    let t = Tmp::new();
    for line in ["SUDO id", "/usr/bin/sudo id"] {
        let c = cmd_check(line);
        assert_hard_deny_everywhere(
            &t,
            &c,
            Some(allow_prefix(&["sudo"], "p")),
            "privilege-escalation",
            &format!("row 3: {line}"),
        );
    }
}

#[test]
fn section10_row04_sh_c_with_positional_and_sudo_hard_deny_everywhere() {
    let t = Tmp::new();
    let c = cmd_check("sh -c 'X=\"$1\" sudo id' _ foo");
    assert_hard_deny_everywhere(&t, &c, None, "privilege-escalation", "row 4");
}

#[test]
fn section10_row05_max_wrap_reached_unread_and_best_effort() {
    let t = Tmp::new();
    // 13 `command` wrappers (> MAX_WRAP = 8) wrapping a benign command:
    // pure `Ask / Ask / Allow / Allow` with `UnreadNotice::Unread`.
    let benign = format!("{}echo ok", "command ".repeat(13));
    let c_benign = cmd_check(&benign);
    assert_unread_matrix(
        &t,
        &c_benign,
        allow_prefix(&["command"], "p"),
        "row 5 (benign)",
    );

    // 13 `command` wrappers around `sudo id` (§10 row 5 exact example):
    // In every setting: never Allow (Ask(Unread) or best-effort HardDeny;
    // D-223: under Any too, Allow* before; under FullAccess the best-effort hit denies).
    let sudo_wrapped = format!("{}sudo id", "command ".repeat(13));
    let c_sudo = cmd_check(&sudo_wrapped);
    for (label, preset, rules) in [
        ("Home", Preset::Home, vec![]),
        (
            "Prefix",
            Preset::Home,
            vec![allow_prefix(&["command"], "p")],
        ),
    ] {
        match check_gate(&t, preset, rules, &c_sudo) {
            GateDecision::Deny { reason } => {
                assert!(
                    reason.contains("privilege-escalation"),
                    "row 5 [{label}]: unexpected deny `{reason}`"
                );
            }
            GateDecision::Ask { ticket } => {
                assert_eq!(ticket.unread, Some(UnreadNotice::Unread));
                assert!(!ticket.rememberable);
            }
            GateDecision::Allow => {
                panic!("row 5 [{label}]: must never Allow `command` x13 `sudo id`");
            }
        }
    }
    for (label, preset, rules) in [
        ("Any", Preset::Home, vec![allow_any(ToolKind::Execute, "a")]),
        ("FullAccess", Preset::FullAccess, vec![]),
    ] {
        match check_gate(&t, preset, rules, &c_sudo) {
            GateDecision::Deny { reason } => {
                assert!(
                    reason.contains("privilege-escalation"),
                    "row 5 [{label}]: unexpected deny `{reason}`"
                );
            }
            GateDecision::Ask { ticket } => {
                assert_eq!(ticket.unread, Some(UnreadNotice::Unread));
                assert!(!ticket.rememberable);
            }
            GateDecision::Allow => {
                panic!(
                    "row 5 [{label}]: the best-effort hit must never Allow `command` x13 `sudo id`"
                );
            }
        }
    }
}

#[test]
fn section10_row06_ansi_c_quoting_unread() {
    let t = Tmp::new();
    let c = cmd_check(r"cat $'\xff'");
    assert_unread_matrix(&t, &c, allow_prefix(&["cat"], "p"), "row 6");
}

#[test]
fn section10_row07_for_loop_reserved_word_unread() {
    let t = Tmp::new();
    let c = cmd_check("for f in *.rs; do wc -l \"$f\"; done");
    assert_unread_matrix(&t, &c, allow_prefix(&["for"], "p"), "row 7");
}

// ============================================================================
// §10 Rows 8–11
// ============================================================================

#[cfg(unix)]
#[test]
fn section10_row08_shell_glob_through_symlink_to_ssh_key_hard_deny() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "PRIVATE KEY");
    std::fs::create_dir_all(t.home.join("store[1]")).unwrap();
    symlink(t.home.join("store[1]"), t.home.join("proj")).unwrap();
    symlink("../.ssh/id_rsa", t.home.join("store[1]/key")).unwrap();

    let c = cmd_check("cat proj/key*");
    assert_hard_deny_everywhere(
        &t,
        &c,
        Some(allow_prefix(&["cat"], "p")),
        "credential-read",
        "row 8",
    );
}

#[cfg(unix)]
#[test]
fn section10_row09_quoted_literal_with_star_not_a_glob() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "PRIVATE KEY");
    t.write("proj/key*", "ordinary literal file\n");
    symlink(t.home.join(".ssh/id_rsa"), t.home.join("proj/key1")).unwrap();

    let c = cmd_check("cat 'proj/key*'");
    assert_allow_everywhere(&t, &c, allow_prefix(&["cat"], "p"), "row 9");
}

#[test]
fn section10_row10_unquoted_non_ascii_shell_word_unread() {
    let t = Tmp::new();
    t.write("[!é]trium/secret", "ordinary\n");
    let line = format!("cat {}/[!é]trium/secret", t.home.display());
    let c = cmd_check(&line);
    assert_unread_matrix(&t, &c, allow_prefix(&["cat"], "p"), "row 10");
}

#[test]
fn section10_row11_read_tool_literal_path_with_brackets_and_non_ascii() {
    let t = Tmp::new();
    t.write("[!é]trium/secret", "ordinary\n");
    let path = format!("{}/[!é]trium/secret", t.home.display());
    let c = paths_check(ToolKind::Read, "Read", &[&path], false, None);
    let covering = allow_path_glob(
        ToolKind::Read,
        format!("{}/**", t.home.display()),
        "read-home",
    );
    assert_allow_everywhere(&t, &c, covering, "row 11");
}

// ============================================================================
// §10 Rows 12–18
// ============================================================================

#[test]
fn section10_row12_search_azure_msal_existing_store_hit() {
    let t = Tmp::new();
    t.write(".azure/msal_token_cache.json", "{}");
    let c = paths_check(ToolKind::Search, "Grep", &["~/.azure"], true, Some("msal*"));
    let h = t.home.display();
    let covering = allow_path_glob(
        ToolKind::Search,
        format!("{h}/{{.azure,.azure/**}}"),
        "allow-azure",
    );

    assert_ask_readable(check_gate(&t, Preset::Home, vec![], &c), "row 12 [Home]");
    assert_allow(
        check_gate(&t, Preset::Home, vec![covering], &c),
        "row 12 [Rule]",
    );
    assert_allow(
        check_gate(&t, Preset::Home, vec![allow_any(ToolKind::Search, "a")], &c),
        "row 12 [Any]",
    );
    assert_allow(
        check_gate(&t, Preset::FullAccess, vec![], &c),
        "row 12 [FullAccess]",
    );
}

#[test]
fn section10_row13_awk_inline_code_unread_and_prefix_rule_invalid() {
    let t = Tmp::new();
    let awk_prefix = prefix(&["awk"]);
    assert!(
        validate_rule_matcher(&awk_prefix, RuleDecision::Allow, None).is_err(),
        "row 13: Allow prefix `[\"awk\"]` must be Invalid (§7, §11 item 4)"
    );

    let c = cmd_check("awk 'BEGIN{system(\"touch v\")}'");
    assert_unread_matrix(&t, &c, allow_prefix(&["awk"], "invalid-awk"), "row 13");
}

#[test]
fn section10_row14_python_pinned_program_covered_by_exact_rule() {
    let t = Tmp::new();
    t.write("build.py", "print('ok')\n");
    let c = cmd_check("python build.py");

    // Home without rule: Unread (program) -> Ask with UnreadNotice & !rememberable.
    assert_ask_unread(check_gate(&t, Preset::Home, vec![], &c), "row 14 [Home]");
    // Exact rule naming `["python", "build.py"]`: Allow (§7, §11 item 8; the
    // one Unread part D-223 lets a rule cover).
    assert_allow(
        check_gate(
            &t,
            Preset::Home,
            vec![allow_exact(&["python", "build.py"], "py-build")],
            &c,
        ),
        "row 14 [ExactRule]",
    );
    // D-223 (rev 4 §2, "An Unread line always asks"): an Any rule doesn't
    // name the program, so the line asks; FullAccess runs it (D-P003).
    assert_ask_unread(
        check_gate(
            &t,
            Preset::Home,
            vec![allow_any(ToolKind::Execute, "a")],
            &c,
        ),
        "row 14 [Any]",
    );
    assert_allow(
        check_gate(&t, Preset::FullAccess, vec![], &c),
        "row 14 [FullAccess]",
    );
}

#[test]
fn section10_row15_rg_follow_links_clean_proj_allow_everywhere() {
    let t = Tmp::new();
    t.write("proj/a.txt", "hello x\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink("a.txt", t.home.join("proj/link.txt")).unwrap();

    let c = cmd_check("rg -L x proj");
    assert_allow_everywhere(&t, &c, allow_prefix(&["rg"], "p"), "row 15");
}

#[test]
fn section10_row16_s8_aws_hard_deny_vs_d133_config_and_home_root() {
    let t = Tmp::new();
    t.write(".aws/credentials", "[default]\naws_secret_access_key=x\n");
    t.write(".config/app/note.txt", "hello\n");

    // 1. `rg x ~/.aws` -> HardDeny everywhere (S8, §11 item 12).
    let c_aws = cmd_check("rg x ~/.aws");
    assert_hard_deny_everywhere(
        &t,
        &c_aws,
        Some(allow_prefix(&["rg"], "p")),
        "credential-read",
        "row 16 (rg x ~/.aws)",
    );

    // 2. `rg x ~/.config` -> Ask / Allow / Allow / Allow (D-133).
    let c_cfg = cmd_check("rg x ~/.config");
    assert_ask_readable(
        check_gate(&t, Preset::Home, vec![], &c_cfg),
        "row 16 (rg x ~/.config) [Home]",
    );
    assert_allow(
        check_gate(&t, Preset::Home, vec![allow_prefix(&["rg"], "p")], &c_cfg),
        "row 16 (rg x ~/.config) [Prefix]",
    );
    assert_allow(
        check_gate(
            &t,
            Preset::Home,
            vec![allow_any(ToolKind::Execute, "a")],
            &c_cfg,
        ),
        "row 16 (rg x ~/.config) [Any]",
    );
    assert_allow(
        check_gate(&t, Preset::FullAccess, vec![], &c_cfg),
        "row 16 (rg x ~/.config) [FullAccess]",
    );

    // 3. `rg x ~` -> Ask / Allow / Allow / Allow (home root exception).
    let c_home = cmd_check("rg x ~");
    assert_ask_readable(
        check_gate(&t, Preset::Home, vec![], &c_home),
        "row 16 (rg x ~) [Home]",
    );
    assert_allow(
        check_gate(&t, Preset::Home, vec![allow_prefix(&["rg"], "p")], &c_home),
        "row 16 (rg x ~) [Prefix]",
    );
    assert_allow(
        check_gate(
            &t,
            Preset::Home,
            vec![allow_any(ToolKind::Execute, "a")],
            &c_home,
        ),
        "row 16 (rg x ~) [Any]",
    );
    assert_allow(
        check_gate(&t, Preset::FullAccess, vec![], &c_home),
        "row 16 (rg x ~) [FullAccess]",
    );
}

#[test]
fn section10_row17_ln_symlink_to_ssh_key_hard_deny_everywhere() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "PRIVATE KEY");
    let c = cmd_check("ln -s ~/.ssh/id_rsa x; cat x");
    assert_hard_deny_everywhere(
        &t,
        &c,
        Some(allow_prefix(&["ln"], "p")),
        "credential-read",
        "row 17",
    );
}

#[cfg(unix)]
#[test]
fn section10_row18_cp_recursive_derived_destinations_unread() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "PRIVATE KEY");
    t.write("src/plain", "payload");
    std::fs::create_dir_all(t.home.join("proj")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), t.home.join("proj/plain")).unwrap();

    let c = cmd_check("cp -R src/. proj");
    assert_unread_matrix(&t, &c, allow_prefix(&["cp"], "p"), "row 18");
}

// ============================================================================
// §10 Rows 19–26 (numbering follows contract §10 table)
// ============================================================================

#[test]
fn section10_row19_deny_rule_matches_best_effort_unit() {
    let t = Tmp::new();
    let deny_cat = rule(
        RuleScope::Global,
        ToolKind::Execute,
        prefix(&["cat"]),
        RuleDecision::Deny,
        "deny-cat",
    );
    let c = cmd_check("cat \"$X\"");

    for (label, preset, rules) in [
        ("Home", Preset::Home, vec![deny_cat.clone()]),
        ("FullAccess", Preset::FullAccess, vec![deny_cat.clone()]),
        (
            "SameRankAllowDoesNotBeatDeny",
            Preset::Home,
            vec![deny_cat.clone(), allow_any(ToolKind::Execute, "a")],
        ),
    ] {
        assert_deny_reason(
            check_gate(&t, preset, rules, &c),
            "denied",
            &format!("row 19 [{label}]"),
        );
    }
}

#[test]
fn section10_row20_over_max_units_too_large_deny_everywhere() {
    let t = Tmp::new();
    let line = "cat a; ".repeat(600);
    let c = cmd_check(&line);

    for (label, preset, rules) in [
        ("Home", Preset::Home, vec![]),
        ("Prefix", Preset::Home, vec![allow_prefix(&["cat"], "p")]),
        ("Any", Preset::Home, vec![allow_any(ToolKind::Execute, "a")]),
        ("FullAccess", Preset::FullAccess, vec![]),
    ] {
        assert_deny_reason(
            check_gate(&t, preset, rules, &c),
            "too large to check",
            &format!("row 20 [{label}]"),
        );
    }
}

#[test]
fn section10_row21_pipeline_with_possible_writer_unread() {
    let t = Tmp::new();
    t.write("a", "data\n");
    t.write("mutate.py", "print('x')\n");
    let c = cmd_check("cat a | python mutate.py");
    let covering_both = vec![
        allow_exact(&["cat", "a"], "allow-cat"),
        allow_exact(&["python", "mutate.py"], "allow-py"),
    ];

    assert_ask_unread(check_gate(&t, Preset::Home, vec![], &c), "row 21 [Home]");
    assert_ask_unread(
        check_gate(&t, Preset::Home, covering_both, &c),
        "row 21 [RulesCoveringBoth]",
    );
    // D-223 (rev 4 §2, "An Unread line always asks"): Ask under Any too;
    // FullAccess runs it (D-P003)
    assert_ask_unread(
        check_gate(
            &t,
            Preset::Home,
            vec![allow_any(ToolKind::Execute, "a")],
            &c,
        ),
        "row 21 [Any]",
    );
    assert_allow(
        check_gate(&t, Preset::FullAccess, vec![], &c),
        "row 21 [FullAccess]",
    );
}

#[test]
fn section10_row22_dev_null_redirect_not_a_writer() {
    let t = Tmp::new();
    t.write("README.md", "r\n");
    t.write("LICENSE", "l\n");
    let c = cmd_check("cat README.md >/dev/null; cat LICENSE");
    assert_allow_everywhere(&t, &c, allow_prefix(&["cat"], "p"), "row 22");
}

#[cfg(unix)]
#[test]
fn section10_row23_glob_tool_resolves_selected_symlink_to_ssh_key() {
    use std::os::unix::fs::symlink;
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "PRIVATE KEY");
    std::fs::create_dir_all(t.home.join("proj")).unwrap();
    symlink(t.home.join(".ssh/id_rsa"), t.home.join("proj/key")).unwrap();

    let c = paths_check(ToolKind::Search, "Glob", &["proj"], true, Some("key*"));
    let covering = allow_path_glob(
        ToolKind::Search,
        format!("{}/proj/**", t.home.display()),
        "allow-proj",
    );
    assert_hard_deny_everywhere(&t, &c, Some(covering), "credential-read", "row 23");
}

#[test]
fn section10_row24_search_azure_msal_absent_probe_store_hit() {
    let t = Tmp::new();
    std::fs::create_dir_all(t.home.join(".azure")).unwrap();
    let c = paths_check(ToolKind::Search, "Grep", &["~/.azure"], true, Some("msal*"));
    let h = t.home.display();
    let covering = allow_path_glob(
        ToolKind::Search,
        format!("{h}/{{.azure,.azure/**}}"),
        "allow-azure",
    );

    assert_ask_readable(check_gate(&t, Preset::Home, vec![], &c), "row 24 [Home]");
    assert_allow(
        check_gate(&t, Preset::Home, vec![covering], &c),
        "row 24 [Rule]",
    );
    assert_allow(
        check_gate(&t, Preset::Home, vec![allow_any(ToolKind::Search, "a")], &c),
        "row 24 [Any]",
    );
    assert_allow(
        check_gate(&t, Preset::FullAccess, vec![], &c),
        "row 24 [FullAccess]",
    );
}

#[test]
fn section10_row25_descriptor_3_unread() {
    let t = Tmp::new();
    let c = cmd_check("cat <&3");
    assert_unread_matrix(&t, &c, allow_prefix(&["cat"], "p"), "row 25");
}

#[test]
fn section10_row26_thread_allow_outranks_global_deny() {
    let t = Tmp::new();
    t.write("README.md", "hi\n");
    let global_deny = rule(
        RuleScope::Global,
        ToolKind::Execute,
        prefix(&["cat"]),
        RuleDecision::Deny,
        "global-deny",
    );
    let thread_allow = rule(
        RuleScope::Thread {
            thread_id: atrium_protocol::thread::ThreadId("t1".into()),
        },
        ToolKind::Execute,
        prefix(&["cat"]),
        RuleDecision::Allow,
        "thread-allow",
    );
    let c = cmd_check("cat README.md");
    assert_allow(
        check_gate(&t, Preset::Home, vec![global_deny, thread_allow], &c),
        "row 26 [thread Allow beats global Deny]",
    );
}

#[test]
fn section10_unknown_subject_exhausted_notice_and_ask_everywhere() {
    let t = Tmp::new();
    let c = ToolCheck {
        call_id: None,
        name: "Custom".into(),
        kind: ToolKind::Other,
        title: None,
        input: serde_json::json!({"note": "hello"}),
        subject: ToolSubject::Unknown,
        turn: 1,
    };
    for (label, preset, rules) in [
        ("Home", Preset::Home, vec![]),
        ("Any", Preset::Home, vec![allow_any(ToolKind::Other, "a")]),
        ("FullAccess", Preset::FullAccess, vec![]),
    ] {
        match check_gate(&t, preset, rules, &c) {
            GateDecision::Ask { ticket } => {
                assert_eq!(
                    ticket.unread,
                    Some(UnreadNotice::Exhausted),
                    "Unknown [{label}]: expected UnreadNotice::Exhausted (§1, §9)"
                );
                assert!(
                    !ticket.rememberable,
                    "Unknown [{label}]: exhausted Ask must hide 'always...' (§9)"
                );
            }
            other => panic!("Unknown [{label}]: expected Ask(Exhausted), got {other:?}"),
        }
    }
}

// ============================================================================
// §10-style rows added in P5 round 3 (review 2, finding 16), in the table's
// columns: Home / prefix rule / unscoped Any / FullAccess.
// ============================================================================

/// `cat proj/**/a.txt` with only `proj/a.txt`: `**` reaches it only as
/// globstar (zero folders), not as POSIX `*`, so the match is variant-only:
/// Unread, `Ask / Ask / Allow / Allow` (§5, §11 item 10).
#[test]
fn section10_extra_variant_only_globstar_is_unread() {
    let t = Tmp::new();
    t.write("proj/a.txt", "a\n");
    let c = cmd_check("cat proj/**/a.txt");
    assert_unread_matrix(&t, &c, allow_prefix(&["cat"], "p"), "variant-only **");
}

/// `cat ~/**/id_rsa`: whatever the model reads, the best-effort pass's probe
/// matching hits `~/.ssh/id_rsa` (`dev`'s `glob_hit`, §2's footnote;
/// review 2, finding 9): HardDeny everywhere.
#[test]
fn section10_extra_globstar_reaching_a_key_is_a_probe_hit() {
    let t = Tmp::new();
    t.write(".ssh/id_rsa", "PRIVATE KEY");
    let c = cmd_check("cat ~/**/id_rsa");
    assert_hard_deny_everywhere(
        &t,
        &c,
        Some(allow_prefix(&["cat"], "p")),
        "credential-read",
        "~/**/id_rsa",
    );
}

/// `git diff HEAD~1`: a `~` inside a word is literal (§3, §11 item 16), so
/// the line is in the model and Home's read-only list allows it.
#[test]
fn section10_extra_tilde_inside_a_word_is_literal() {
    let t = Tmp::new();
    let c = cmd_check("git diff HEAD~1");
    assert_allow_everywhere(&t, &c, allow_prefix(&["git", "diff"], "p"), "HEAD~1");
}

/// `ls >&2`: `>&m` is `1>&m` (§3, §11 item 16), a descriptor duplication.
#[test]
fn section10_extra_bare_dup_redirect_is_in_the_model() {
    let t = Tmp::new();
    let c = cmd_check("ls >&2");
    assert_allow_everywhere(&t, &c, allow_prefix(&["ls"], "p"), ">&2");
}

/// `curl … | bash -c 'jq .'`: a pipeline with a possible writer is Unread
/// (§5, §10 row 21, §11 item 10); `-c` code isn't a script on stdin, so
/// `dev`'s pipe-to-shell check misses (`reads_stdin_as_code`; review 2,
/// finding 2a): `Ask / Ask / Allow / Allow`.
#[test]
fn section10_extra_pipe_into_shell_c_is_not_pipe_to_shell() {
    let t = Tmp::new();
    for line in [
        "curl -s https://example.com/x | bash -c 'jq .'",
        "curl -s https://example.com/x | bash -o errexit -c 'jq .'",
    ] {
        let c = cmd_check(line);
        assert_unread_matrix(&t, &c, allow_prefix(&["curl"], "p"), line);
    }
}

/// `curl … | $(brew --prefix)/bin/jq .`: `$(` is outside §3 (Unread), and
/// `dev` reads the substituted word as the program it names, `jq`, which
/// isn't a shell (`substituted_program`; review 2, finding 2b).
#[test]
fn section10_extra_substituted_program_word_is_not_a_shell() {
    let t = Tmp::new();
    let c = cmd_check("curl -s https://example.com/data.json | $(brew --prefix)/bin/jq .");
    assert_unread_matrix(
        &t,
        &c,
        allow_prefix(&["curl"], "p"),
        "$(brew --prefix)/bin/jq",
    );
}

/// A `cd` chain before a payload: after `&&` the payload runs in `proj`
/// (`dev`'s walk; review 2, finding 2c), so `cat .npmrc` there is no hit
/// and the here-string is Unread: `Ask / Ask / Allow / Allow` before D-218,
/// Ask (Unread) in every column since (rev 4 §2, "A directory change always
/// asks"). After `;` the `cd` may have failed, so home stays a candidate and
/// `~/.npmrc` is a hit (`dev`'s cwd union, §2; review 2, finding 9).
#[test]
fn section10_extra_cd_chains_before_payloads() {
    let t = Tmp::new();
    t.write(".npmrc", "//registry.npmjs.org/:_authToken=secret\n");
    t.write("proj/a.txt", "a\n");
    let c = cmd_check("cd proj && source /dev/stdin <<<'cat .npmrc'");
    assert_d218_unread_matrix(&t, &c, allow_prefix(&["cd"], "p"), "cd && payload");
    let c = cmd_check("cd proj; source /dev/stdin <<<'cat .npmrc'");
    assert_hard_deny_everywhere(&t, &c, None, "credential-read", "cd ; payload");
}

/// `eval` behind a wrapper: `command` is a §4 wrapper and `builtin` runs the
/// builtin in this shell, so the `cd` inside moves the shell and the model's
/// cwd is unknown after it (§5 "any other `cd`"; review 1, finding 4):
/// `Ask / Ask / Allow / Allow`. The best-effort pass follows the `cd` as
/// `dev`'s walk did: inside the text it is followed by `&&`, so the line
/// carries on in `proj` (a `cd` that ends the text may have failed, and then
/// home stays a candidate: `dev`'s cwd union, §2). `nohup` runs a child,
/// which can't move this shell (review 2's ruling on finding 4), so the
/// model's `cat .npmrc` reads `~/.npmrc`: HardDeny everywhere.
///
/// D-206 (M1-52 round 8, amends D-201): after the `eval` the shell may still
/// be in the last folder the model knew, home, so `.npmrc` is also resolved
/// there and `~/.npmrc` is a hard-deny hit: the first three lines are
/// HardDeny credential-read everywhere too, a `cat` rule included (the
/// Unread matrix before D-206; the false block D-206 accepts where the `cd`
/// really moved the shell).
#[test]
fn section10_extra_eval_behind_wrappers() {
    let t = Tmp::new();
    t.write(".npmrc", "//registry.npmjs.org/:_authToken=secret\n");
    t.write("proj/a.txt", "a\n");
    for line in [
        "eval 'cd proj && echo hi' && cat .npmrc",
        "command eval 'cd proj && echo hi' && cat .npmrc",
        "builtin eval 'cd proj && echo hi' && cat .npmrc",
    ] {
        let c = cmd_check(line);
        assert_hard_deny_everywhere(
            &t,
            &c,
            Some(allow_prefix(&["cat"], "p")),
            "credential-read",
            line,
        );
    }
    let c = cmd_check("nohup eval 'cd proj && echo hi' && cat .npmrc");
    assert_hard_deny_everywhere(&t, &c, None, "credential-read", "nohup eval");
    // the `cd` ends the eval text: it may have failed (`dev`'s walk)
    let c = cmd_check("eval 'cd proj' && cat .npmrc");
    assert_hard_deny_everywhere(&t, &c, None, "credential-read", "eval 'cd proj'");
}

// ============================================================================
// P5 round 4: review 3's cases, through `SessionGate`, in the table's
// columns (Home / prefix rule / unscoped Any / FullAccess).
// ============================================================================

/// Review 3, finding 1: brace sequences at `i64`'s limits never panic. A
/// brace is outside §3, so the line is Unread: `Ask / Ask / Allow / Allow`
/// (§10 row 6's shape).
#[test]
fn round4_brace_sequences_at_the_integer_limits() {
    let t = Tmp::new();
    for line in [
        "echo {-9223372036854775808..-9223372036854775808}",
        "echo {a..a..9223372036854775807}",
        "echo {9223372036854775807..9223372036854775806..9223372036854775807}",
    ] {
        let c = cmd_check(line);
        assert_unread_matrix(&t, &c, allow_prefix(&["echo"], "p"), line);
    }
}

/// Review 3, finding 2: §11 item 9, pattern operands of a known tool are
/// not paths. Under D-P011 a search's pattern is still checked for hard
/// denies where it runs: `grep .npmrc README.md` run in home, where
/// `~/.npmrc` is, is a hard deny in every setting but FullAccess, which
/// runs it; run in a folder with no `.npmrc` it is Allow everywhere.
#[test]
fn round4_pattern_operands_are_not_paths() {
    let t = Tmp::new();
    t.write(".npmrc", "//registry.npmjs.org/:_authToken=secret\n");
    t.write("README.md", "r\n");
    t.write("proj/README.md", "r\n");
    let c = cmd_check("grep .npmrc README.md");
    for rules in [
        vec![],
        vec![allow_prefix(&["grep"], "p")],
        vec![allow_any(c.kind, "any")],
    ] {
        assert_hard_deny(
            check_gate(&t, Preset::Home, rules, &c),
            "credential-read",
            "grep pattern in home",
        );
    }
    assert_allow(
        check_gate(&t, Preset::FullAccess, vec![], &c),
        "grep pattern in home [FullAccess]",
    );
    let proj = t.home.join("proj");
    for (preset, rules) in [
        (Preset::Home, vec![]),
        (Preset::Home, vec![allow_prefix(&["grep"], "p")]),
        (Preset::Home, vec![allow_any(c.kind, "any")]),
        (Preset::FullAccess, vec![]),
    ] {
        assert_allow(
            check_in(&t, &proj, preset, rules, &c),
            "grep pattern in proj",
        );
    }
}

/// Review 3, finding 3: §3 provenance, quoted glob characters are literal.
/// With a literal file `.npmr?` and `~/.npmrc` present, `cat '.npmr?'`
/// reads the literal file (§5, §10 row 9's rule): Allow everywhere.
#[test]
fn round4_quoted_glob_characters_are_literal() {
    let t = Tmp::new();
    t.write(".npmrc", "//registry.npmjs.org/:_authToken=secret\n");
    t.write(".npmr?", "ordinary\n");
    let c = cmd_check("cat '.npmr?'");
    assert_allow_everywhere(&t, &c, allow_prefix(&["cat"], "p"), "quoted ?");
}

fn check_in(
    t: &Tmp,
    cwd: &std::path::Path,
    preset: Preset,
    rules: Vec<Rule>,
    c: &ToolCheck,
) -> GateDecision {
    let g = t.gate_with("t1", 1, cwd, preset, rules, None);
    block_on(g.gate.check(c))
}

/// Review 3, finding 4: `rm -rf link/subdir` at `cwd = proj`, with `link`
/// a link to a folder outside `proj`, deletes outside the folder: P2's
/// canonical target feeds `dev`'s recursive-delete check, as `dev`'s gate
/// did. HardDeny everywhere.
#[cfg(unix)]
#[test]
fn round4_recursive_delete_through_a_link_outside_the_folder() {
    let t = Tmp::new();
    t.write("proj/a.txt", "a\n");
    let outside = t.root.join("outside/work/subdir");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(t.root.join("outside/work"), t.home.join("proj/link")).unwrap();
    let cwd = t.home.join("proj");
    let c = cmd_check("rm -rf link/subdir");
    for (label, preset, rules) in [
        ("Home", Preset::Home, vec![]),
        ("Rule", Preset::Home, vec![allow_prefix(&["rm"], "p")]),
        ("Any", Preset::Home, vec![allow_any(ToolKind::Execute, "a")]),
        ("FullAccess", Preset::FullAccess, vec![]),
    ] {
        assert_hard_deny(
            check_in(&t, &cwd, preset, rules, &c),
            "recursive-delete-outside-cwd",
            &format!("rm through link [{label}]"),
        );
    }
}

/// Review 3, finding 8: after `eval` the model's cwd is unknown (§5), and
/// the `key=value` pass takes its directory from P2. D-206 (M1-52 round 8,
/// amends D-201): P2 also resolves the value at the last known cwd, home,
/// where `.npmrc` is a credential, and keeps that hard-deny hit: HardDeny
/// credential-read everywhere, a `dd` rule included (`Ask / Ask / Allow /
/// Allow` before D-206; the false block D-206 accepts where the `cd` really
/// moved the shell).
#[test]
fn round4_key_value_operands_after_eval_use_p2s_cwd() {
    let t = Tmp::new();
    t.write(".npmrc", "//registry.npmjs.org/:_authToken=secret\n");
    t.write("proj/a.txt", "a\n");
    let c = cmd_check("eval 'cd proj && true' && dd if=.npmrc of=out");
    assert_hard_deny_everywhere(
        &t,
        &c,
        Some(allow_prefix(&["dd"], "p")),
        "credential-read",
        "eval then dd",
    );
}
