use std::path::Path;

use atrium_agents::ToolCheck;
use atrium_protocol::agent::{Provider, ToolKind, UnreadNotice};
use atrium_protocol::policy::{
    Preset, Rule, RuleDecision, RuleId, RuleMatcher, RuleOrigin, RuleScope, ToolSubject,
};
use atrium_protocol::thread::ThreadId;
use serde_json::json;

use crate::policy::limits;
use crate::policy::model::{
    BestEffortRecord, CallOutcome, Cap, ComputeBudget, DirEntry, ExhaustReason, FoldRules, FsCaps,
    Hit, HitMatch, HitSource, PartId, PartOutcome, PartResult, PathMetadata, ProtectedSet,
    ResolveError, RuleCoverage, UnitIndex, UnitRuleCoverage, UnreadReason,
};
use crate::policy::v4::lex::lex_best_effort;
use crate::policy::v4::paths::PathResolver;
use crate::{PolicyInput, PolicyVerdict};

use super::{
    decide, evaluate_call, evaluate_call_with_budget, run_best_effort, unread_notice_for_outcome,
};

/// An empty virtual filesystem, like `DefaultPolicy`'s resolver: nothing
/// exists. (Round 1's resolver answered `stat` with "a directory" for every
/// path while `lstat` said it was absent, so `~/.ssh` looked like an existing
/// folder that could not be listed, and `cat ~/.ssh/config` asked: P5
/// review 1, finding 8, the trace of `tests.rs:390`.)
struct VirtualTestResolver;

impl PathResolver for VirtualTestResolver {
    fn stat(
        &self,
        path: &[u8],
        caps: &mut FsCaps,
        budget: &mut ComputeBudget,
    ) -> Result<PathMetadata, ResolveError> {
        caps.charge_stat()?;
        budget.charge(path.len().max(1) as u64)?;
        Err(ResolveError::NotFound)
    }

    fn lstat(
        &self,
        path: &[u8],
        caps: &mut FsCaps,
        budget: &mut ComputeBudget,
    ) -> Result<PathMetadata, ResolveError> {
        caps.charge_stat()?;
        budget.charge(path.len().max(1) as u64)?;
        Err(ResolveError::NotFound)
    }

    fn read_link(
        &self,
        path: &[u8],
        caps: &mut FsCaps,
        budget: &mut ComputeBudget,
    ) -> Result<Vec<u8>, ResolveError> {
        caps.charge_link_read()?;
        budget.charge(path.len().max(1) as u64)?;
        Err(ResolveError::NotFound)
    }

    fn canonicalize(
        &self,
        path: &[u8],
        caps: &mut FsCaps,
        budget: &mut ComputeBudget,
    ) -> Result<Vec<u8>, ResolveError> {
        caps.charge_canonicalize()?;
        budget.charge(path.len().max(1) as u64)?;
        Err(ResolveError::NotFound)
    }

    fn read_dir(
        &self,
        path: &[u8],
        caps: &mut FsCaps,
        budget: &mut ComputeBudget,
    ) -> Result<Vec<DirEntry>, ResolveError> {
        caps.charge_dir_open()?;
        budget.charge(path.len().max(1) as u64)?;
        Err(ResolveError::NotFound)
    }
}

fn default_protected() -> ProtectedSet {
    ProtectedSet {
        home: b"/h/u".to_vec(),
        cwd: b"/h/u".to_vec(),
        atrium_data_paths: vec![b"/h/u/.local/share/atrium".to_vec()],
        atrium_protected_paths: vec![b"/h/u/.config/atrium".to_vec()],
        hard_deny_identities: Vec::new(),
        write_only_hard_deny_identities: Vec::new(),
        identity_gaps: Vec::new(),
        store_identities: Vec::new(),
        ssh_linked_dirs: Vec::new(),
        folds: FoldRules::REV4,
        atrium_prefix_count: 0,
    }
}

fn cmd_check(line: &str) -> ToolCheck {
    ToolCheck {
        call_id: None,
        kind: ToolKind::Execute,
        name: "Bash".into(),
        title: None,
        input: json!({ "command": line }),
        subject: ToolSubject::Command {
            line: line.into(),
            cwd: None,
        },
        turn: 1,
    }
}

fn eval_cmd(line: &str, rules: &[Rule], preset: Preset) -> crate::policy::model::CallEvaluation {
    let check = cmd_check(line);
    let data = vec![Path::new("/h/u/.local/share/atrium").to_path_buf()];
    let prot_paths = vec![Path::new("/h/u/.config/atrium").to_path_buf()];
    let thread = ThreadId("t1".into());
    let input = PolicyInput {
        check: &check,
        thread: &thread,
        provider: Provider::Claude,
        preset,
        cwd: Path::new("/h/u"),
        home: Path::new("/h/u"),
        atrium_data_paths: &data,
        atrium_protected_paths: &prot_paths,
        resolved_paths: &[],
        folder: None,
        git_dirs: &[],
        workspace_id: None,
    };
    let protected = default_protected();
    evaluate_call(&input, rules, &protected, &VirtualTestResolver)
}

#[test]
fn decide_six_step_precedence_and_settings_table() {
    let empty_cov = RuleCoverage::default();

    // Step 1: TooLarge beats HardDenyHit and Deny rule.
    let mut o_tl = CallOutcome::default();
    o_tl.parts.push(PartResult {
        part: PartId::WholeCall,
        outcome: PartOutcome::HardDenyHit(Hit {
            hard_deny_id: Some("privilege-escalation"),
            source: HitSource::BestEffort,
            matched: HitMatch::CommandWord {
                word: "sudo".into(),
            },
            part: PartId::WholeCall,
        }),
    });
    o_tl.parts.push(PartResult {
        part: PartId::WholeCall,
        outcome: PartOutcome::TooLarge(Cap::Bytes),
    });
    assert!(matches!(
        decide(&o_tl, &empty_cov, Preset::FullAccess, true),
        PolicyVerdict::Deny { ref reason, rule: None } if reason == "too large to check"
    ));

    // Step 2: HardDenyHit beats Deny rule, multiply-linked, Exhausted, and FullAccess.
    let mut o_hd = CallOutcome {
        multiply_linked_file: true,
        parts: vec![
            PartResult {
                part: PartId::WholeCall,
                outcome: PartOutcome::Exhausted(ExhaustReason::ComputeBudget),
            },
            PartResult {
                part: PartId::Unit(UnitIndex(0)),
                outcome: PartOutcome::HardDenyHit(Hit {
                    hard_deny_id: Some("credential-read"),
                    source: HitSource::Model,
                    matched: HitMatch::ProtectedPath {
                        path: b"/h/u/.ssh/id_rsa".to_vec(),
                    },
                    part: PartId::Unit(UnitIndex(0)),
                }),
            },
        ],
    };
    let deny_cov = RuleCoverage {
        deny: Some(("denied".into(), RuleId("d1".into()))),
        ..Default::default()
    };
    assert_eq!(
        decide(&o_hd, &deny_cov, Preset::FullAccess, true),
        PolicyVerdict::HardDeny {
            id: "credential-read"
        }
    );

    // Step 3: Winning Deny beats multiply-linked, Exhausted, and FullAccess.
    o_hd.parts.pop();
    assert_eq!(
        decide(&o_hd, &deny_cov, Preset::FullAccess, true),
        PolicyVerdict::Deny {
            reason: "denied".into(),
            rule: Some(RuleId("d1".into())),
        }
    );

    // Step 4: multiply_linked_file asks even in FullAccess and under unscoped Any.
    let any_cov = RuleCoverage {
        deny: None,
        per_unit: vec![UnitRuleCoverage {
            allow_rule: Some(RuleId("any".into())),
            unscoped_any_allow: true,
            covers_pinned_program: false,
        }],
        unscoped_any_rule: Some(RuleId("any".into())),
    };
    let o_ml = CallOutcome {
        parts: vec![PartResult {
            part: PartId::Unit(UnitIndex(0)),
            outcome: PartOutcome::Clear,
        }],
        multiply_linked_file: true,
    };
    assert_eq!(
        decide(&o_ml, &any_cov, Preset::FullAccess, true),
        PolicyVerdict::Ask
    );

    // Step 5: Exhausted asks everywhere (Home, prefix, Any, FullAccess).
    let o_ex = CallOutcome {
        parts: vec![PartResult {
            part: PartId::WholeCall,
            outcome: PartOutcome::Exhausted(ExhaustReason::ComputeBudget),
        }],
        multiply_linked_file: false,
    };
    assert_eq!(
        decide(&o_ex, &any_cov, Preset::FullAccess, true),
        PolicyVerdict::Ask
    );

    // Step 6: Unread (program) covered ONLY by pinned program rule (not plain prefix).
    let o_prog = CallOutcome {
        parts: vec![PartResult {
            part: PartId::Unit(UnitIndex(0)),
            outcome: PartOutcome::Unread(UnreadReason::Program {
                program_words: vec!["python".into(), "build.py".into()],
            }),
        }],
        multiply_linked_file: false,
    };
    let unpinned_cov = RuleCoverage {
        deny: None,
        per_unit: vec![UnitRuleCoverage {
            allow_rule: Some(RuleId("r1".into())),
            unscoped_any_allow: false,
            covers_pinned_program: false,
        }],
        unscoped_any_rule: None,
    };
    assert_eq!(
        decide(&o_prog, &unpinned_cov, Preset::Home, false),
        PolicyVerdict::Ask
    );
    let pinned_cov = RuleCoverage {
        deny: None,
        per_unit: vec![UnitRuleCoverage {
            allow_rule: Some(RuleId("r1".into())),
            unscoped_any_allow: false,
            covers_pinned_program: true,
        }],
        unscoped_any_rule: None,
    };
    assert_eq!(
        decide(&o_prog, &pinned_cov, Preset::Home, false),
        PolicyVerdict::Allow {
            rule: Some(RuleId("r1".into()))
        }
    );

    // Careful preset asks on Home-readonly Clear when no rule covers it.
    let o_clear = CallOutcome {
        parts: vec![PartResult {
            part: PartId::Unit(UnitIndex(0)),
            outcome: PartOutcome::Clear,
        }],
        multiply_linked_file: false,
    };
    assert_eq!(
        decide(&o_clear, &empty_cov, Preset::Careful, true),
        PolicyVerdict::Ask
    );
    assert_eq!(
        decide(&o_clear, &empty_cov, Preset::Home, true),
        PolicyVerdict::Allow { rule: None }
    );
}

#[test]
fn d150_too_large_beats_exhausted_even_with_zero_budget() {
    let huge = "a".repeat(limits::MAX_BYTES + 1);
    let check = cmd_check(&huge);
    let data = vec![];
    let prot_paths = vec![];
    let thread = ThreadId("t1".into());
    let input = PolicyInput {
        check: &check,
        thread: &thread,
        provider: Provider::Claude,
        preset: Preset::FullAccess,
        cwd: Path::new("/h/u"),
        home: Path::new("/h/u"),
        atrium_data_paths: &data,
        atrium_protected_paths: &prot_paths,
        resolved_paths: &[],
        folder: None,
        git_dirs: &[],
        workspace_id: None,
    };
    let protected = default_protected();
    let mut zero_budget = ComputeBudget::new(0, 0);
    let ev = evaluate_call_with_budget(
        &input,
        &[],
        &protected,
        &VirtualTestResolver,
        &mut zero_budget,
    );
    assert!(matches!(
        ev.verdict,
        PolicyVerdict::Deny { ref reason, rule: None } if reason == "too large to check"
    ));
}

#[test]
fn exhaustion_asks_everywhere_and_never_creates_a_hit() {
    let check = cmd_check("cat README.md");
    let data = vec![];
    let prot_paths = vec![];
    let thread = ThreadId("t1".into());
    let input = PolicyInput {
        check: &check,
        thread: &thread,
        provider: Provider::Claude,
        preset: Preset::FullAccess,
        cwd: Path::new("/h/u"),
        home: Path::new("/h/u"),
        atrium_data_paths: &data,
        atrium_protected_paths: &prot_paths,
        resolved_paths: &[],
        folder: None,
        git_dirs: &[],
        workspace_id: None,
    };
    let protected = default_protected();
    let any_rule = [Rule {
        id: RuleId("any".into()),
        scope: RuleScope::Global,
        tool_kind: ToolKind::Execute,
        tool_name: None,
        matcher: RuleMatcher::Any,
        path_scope: None,
        decision: RuleDecision::Allow,
        origin: RuleOrigin::Settings,
        created_at_ms: 0,
    }];
    for units in [0u64, 1, 5, 20, 80] {
        let mut b = ComputeBudget::new(units, 1024);
        let ev =
            evaluate_call_with_budget(&input, &any_rule, &protected, &VirtualTestResolver, &mut b);
        assert!(
            !ev.outcome.parts.iter().any(|p| matches!(
                p.outcome,
                PartOutcome::HardDenyHit(_) | PartOutcome::StoreHit(_)
            )),
            "exhaustion at {units} created a hit: {:?}",
            ev.outcome.parts
        );
        if ev
            .outcome
            .parts
            .iter()
            .any(|p| matches!(p.outcome, PartOutcome::Exhausted(_)))
        {
            assert_eq!(ev.verdict, PolicyVerdict::Ask, "units={units}");
            assert_eq!(
                unread_notice_for_outcome(&ev.outcome),
                Some(UnreadNotice::Exhausted)
            );
            assert!(ev.remember_matcher.is_none());
        }
    }
}

/// Round 5 (review round 4, finding 4; §9): a budget that runs out on the
/// last charges of a command line, D-223's look at the parts included,
/// still shows the Exhausted notice on the Ask. Each budget from just
/// under the line's whole cost up to it, in Home and FullAccess.
#[test]
fn a_budget_spent_at_the_end_still_shows_exhausted() {
    let check = cmd_check("cat README.md");
    let data = vec![];
    let prot_paths = vec![];
    let thread = ThreadId("t1".into());
    let protected = default_protected();
    for preset in [Preset::Home, Preset::FullAccess] {
        let input = PolicyInput {
            check: &check,
            thread: &thread,
            provider: Provider::Claude,
            preset,
            cwd: Path::new("/h/u"),
            home: Path::new("/h/u"),
            atrium_data_paths: &data,
            atrium_protected_paths: &prot_paths,
            resolved_paths: &[],
            folder: None,
            git_dirs: &[],
            workspace_id: None,
        };
        let run = |units: u64| {
            let mut b = ComputeBudget::new(units, 1 << 30);
            let ev =
                evaluate_call_with_budget(&input, &[], &protected, &VirtualTestResolver, &mut b);
            (b.is_exhausted(), ev)
        };
        // the smallest budget the line runs to its end on (the Deny
        // reserve comes out of it, so it is found, not computed)
        let (mut lo, mut hi) = (0u64, 1u64 << 30);
        let (spent, ev) = run(hi);
        assert!(!spent, "{preset:?}");
        assert_eq!(
            ev.verdict,
            PolicyVerdict::Allow { rule: None },
            "{preset:?}"
        );
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            if run(mid).0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        for units in hi.saturating_sub(64)..hi {
            let (spent, ev) = run(units);
            assert!(spent, "{preset:?} units={units}");
            assert_eq!(ev.verdict, PolicyVerdict::Ask, "{preset:?} units={units}");
            assert_eq!(
                unread_notice_for_outcome(&ev.outcome),
                Some(UnreadNotice::Exhausted),
                "{preset:?} units={units}"
            );
        }
    }
}

#[test]
fn home_readonly_reads_ssh_config_and_atrium_protected_paths_and_grep_pattern_relaxed() {
    assert_eq!(
        eval_cmd("cat ~/.ssh/config", &[], Preset::Home).verdict,
        PolicyVerdict::Allow { rule: None }
    );
    assert_eq!(
        eval_cmd("ls ~/.ssh", &[], Preset::Home).verdict,
        PolicyVerdict::Allow { rule: None }
    );
    assert_eq!(
        eval_cmd("cat ~/.config/atrium/config.toml", &[], Preset::Home).verdict,
        PolicyVerdict::Allow { rule: None }
    );
    assert_eq!(
        eval_cmd("rm ~/.config/atrium/config.toml", &[], Preset::Home).verdict,
        PolicyVerdict::HardDeny { id: "atrium-self" }
    );
    // §11 item 9: `grep .npmrc README.md` stops being blocked!
    assert_eq!(
        eval_cmd("grep .npmrc README.md", &[], Preset::Home).verdict,
        PolicyVerdict::Allow { rule: None }
    );
    // Modeled `sh -c` expands inner unit without bogus `UnsupportedNestedShellForm`.
    let sh_ev = eval_cmd("sh -c 'cat README.md'", &[], Preset::Home);
    assert_eq!(sh_ev.verdict, PolicyVerdict::Ask);
    assert_eq!(unread_notice_for_outcome(&sh_ev.outcome), None);
    assert_eq!(
        eval_cmd("sh -c 'cat ~/.ssh/id_rsa'", &[], Preset::Home).verdict,
        PolicyVerdict::HardDeny {
            id: "credential-read"
        }
    );
}

#[test]
fn best_effort_direct_catches_folded_sudo_and_globs() {
    let protected = default_protected();
    let mut b = ComputeBudget::with_default_limits();
    let rec: BestEffortRecord = lex_best_effort(&["SUDO id"], &mut b).unwrap();
    let hits = run_best_effort(&rec, &protected, &mut b).unwrap();
    assert!(hits.iter().any(|r| matches!(
        &r.outcome,
        PartOutcome::HardDenyHit(h) if h.hard_deny_id == Some("privilege-escalation")
    )));
}

/// Contract §13 Properties 3 & 4:
/// - Compute or allocation exhaustion with no earlier decision is `Ask` in
///   every setting (Home, Careful, prefix rule, unscoped Any rule, FullAccess),
///   with `UnreadNotice::Exhausted` and `remember_matcher == None`.
/// - Exhaustion NEVER creates a `HardDenyHit` or `StoreHit` on clean inputs.
/// - When a hard-deny hit is discovered BEFORE exhaustion, that hit stands
///   (`HardDeny`); when exhaustion happens before discovery, the verdict is
///   `Ask` (never `Allow`).
#[test]
fn section13_properties_3_and_4_exhaustion_across_subjects_and_settings() {
    let protected = default_protected();
    let data = vec![Path::new("/h/u/.local/share/atrium").to_path_buf()];
    let prot_paths = vec![Path::new("/h/u/.config/atrium").to_path_buf()];
    let thread = ThreadId("t1".into());

    let clean_checks: Vec<(&str, ToolCheck)> = vec![
        ("cmd_simple", cmd_check("cat README.md")),
        (
            "cmd_multi",
            cmd_check("cat README.md >/dev/null; head -n 5 proj/a.txt; ls proj"),
        ),
        (
            "cmd_unread",
            cmd_check("for f in *.rs; do wc -l \"$f\"; done"),
        ),
        (
            "paths_read",
            ToolCheck {
                call_id: None,
                kind: ToolKind::Read,
                name: "Read".into(),
                title: None,
                input: json!({ "paths": ["proj/a.txt"] }),
                subject: ToolSubject::Paths {
                    paths: vec!["proj/a.txt".into()],
                    glob: None,
                    recursive: false,
                },
                turn: 1,
            },
        ),
        (
            "paths_search_glob",
            ToolCheck {
                call_id: None,
                kind: ToolKind::Search,
                name: "Grep".into(),
                title: None,
                input: json!({ "paths": ["proj"], "glob": "*.rs" }),
                subject: ToolSubject::Paths {
                    paths: vec!["proj".into()],
                    glob: Some("*.rs".into()),
                    recursive: true,
                },
                turn: 1,
            },
        ),
        (
            "fetch_https",
            ToolCheck {
                call_id: None,
                kind: ToolKind::Fetch,
                name: "WebFetch".into(),
                title: None,
                input: json!({ "url": "https://example.com/docs" }),
                subject: ToolSubject::Fetch {
                    url: "https://example.com/docs".into(),
                },
                turn: 1,
            },
        ),
        (
            "mcp_clean",
            ToolCheck {
                call_id: None,
                kind: ToolKind::Other,
                name: "mcp__demo__echo".into(),
                title: None,
                input: json!({ "text": "hello world", "path": "proj/a.txt" }),
                subject: ToolSubject::Mcp {
                    server: "demo".into(),
                    tool: "echo".into(),
                },
                turn: 1,
            },
        ),
        (
            "none_subject",
            ToolCheck {
                call_id: None,
                kind: ToolKind::Other,
                name: "TodoWrite".into(),
                title: None,
                input: json!({}),
                subject: ToolSubject::None,
                turn: 1,
            },
        ),
    ];

    let unit_cutoffs = [0u64, 1, 2, 5, 10, 25, 60, 150, 400, 1_000, 3_000];
    let alloc_cutoffs = [0usize, 16, 64, 256, 1_024];

    for (label, check) in &clean_checks {
        let any_rule = Rule {
            id: RuleId("any".into()),
            scope: RuleScope::Global,
            tool_kind: check.kind,
            tool_name: None,
            matcher: RuleMatcher::Any,
            path_scope: None,
            decision: RuleDecision::Allow,
            origin: RuleOrigin::Settings,
            created_at_ms: 0,
        };
        let prefix_rule = Rule {
            id: RuleId("pfx".into()),
            scope: RuleScope::Global,
            tool_kind: ToolKind::Execute,
            tool_name: None,
            matcher: RuleMatcher::CommandPrefix {
                argv: vec!["cat".into()],
            },
            path_scope: None,
            decision: RuleDecision::Allow,
            origin: RuleOrigin::Settings,
            created_at_ms: 0,
        };

        let settings: [(&str, Preset, &[Rule]); 5] = [
            ("Home", Preset::Home, &[]),
            ("Careful", Preset::Careful, &[]),
            ("Prefix", Preset::Home, std::slice::from_ref(&prefix_rule)),
            ("Any", Preset::Home, std::slice::from_ref(&any_rule)),
            ("FullAccess", Preset::FullAccess, &[]),
        ];

        for (slabel, preset, rules) in settings {
            let input = PolicyInput {
                check,
                thread: &thread,
                provider: Provider::Claude,
                preset,
                cwd: Path::new("/h/u"),
                home: Path::new("/h/u"),
                atrium_data_paths: &data,
                atrium_protected_paths: &prot_paths,
                resolved_paths: &[],
                folder: None,
                git_dirs: &[],
                workspace_id: None,
            };

            let mut budgets = Vec::new();
            for &u in &unit_cutoffs {
                budgets.push((u, 64 * 1024usize));
            }
            for &a in &alloc_cutoffs {
                budgets.push((100_000u64, a));
            }

            for (u, a) in budgets {
                let mut b = ComputeBudget::new(u, a);
                let ev = evaluate_call_with_budget(
                    &input,
                    rules,
                    &protected,
                    &VirtualTestResolver,
                    &mut b,
                );

                // Property 4: exhaustion NEVER creates a HardDenyHit or StoreHit.
                assert!(
                    !ev.outcome.parts.iter().any(|p| matches!(
                        p.outcome,
                        PartOutcome::HardDenyHit(_) | PartOutcome::StoreHit(_)
                    )),
                    "Property 4 violated ({label}, {slabel}, u={u}, a={a}): {:?}",
                    ev.outcome.parts
                );

                // Property 3: Exhausted with no earlier decision is Ask everywhere.
                let has_exhausted = ev
                    .outcome
                    .parts
                    .iter()
                    .any(|p| matches!(p.outcome, PartOutcome::Exhausted(_)));
                if has_exhausted {
                    assert_eq!(
                        ev.verdict,
                        PolicyVerdict::Ask,
                        "Property 3 violated ({label}, {slabel}, u={u}, a={a})"
                    );
                    assert_eq!(
                        unread_notice_for_outcome(&ev.outcome),
                        Some(UnreadNotice::Exhausted),
                        "({label}, {slabel}, u={u}, a={a})"
                    );
                    assert!(
                        ev.remember_matcher.is_none(),
                        "({label}, {slabel}, u={u}, a={a})"
                    );
                }
            }
        }
    }

    // Hit-bearing input across exhaustion cutoffs: NEVER Allow (either HardDeny
    // when hit was found before budget ran out, or Ask when exhausted earlier).
    let hit_check = cmd_check("cat ~/.ssh/id_rsa");
    let any_exec = [Rule {
        id: RuleId("any".into()),
        scope: RuleScope::Global,
        tool_kind: ToolKind::Execute,
        tool_name: None,
        matcher: RuleMatcher::Any,
        path_scope: None,
        decision: RuleDecision::Allow,
        origin: RuleOrigin::Settings,
        created_at_ms: 0,
    }];
    for (preset, rules) in [
        (Preset::Home, &[][..]),
        (Preset::Home, &any_exec[..]),
        (Preset::FullAccess, &[][..]),
    ] {
        let input = PolicyInput {
            check: &hit_check,
            thread: &thread,
            provider: Provider::Claude,
            preset,
            cwd: Path::new("/h/u"),
            home: Path::new("/h/u"),
            atrium_data_paths: &data,
            atrium_protected_paths: &prot_paths,
            resolved_paths: &[],
            folder: None,
            git_dirs: &[],
            workspace_id: None,
        };
        for &u in &unit_cutoffs {
            let mut b = ComputeBudget::new(u, 64 * 1024);
            let ev =
                evaluate_call_with_budget(&input, rules, &protected, &VirtualTestResolver, &mut b);
            assert!(
                matches!(
                    ev.verdict,
                    PolicyVerdict::HardDeny {
                        id: "credential-read"
                    } | PolicyVerdict::Ask
                ),
                "hit input under exhaustion (preset={preset:?}, u={u}): got {:?}",
                ev.verdict
            );
        }
    }
}

/// Round 2, finding 9: a winning Deny rule decides before exhaustion (§1
/// step 3 comes before step 5). Over a sweep of budget cutoffs on a padded
/// line the call is never Allow; at least one cutoff exhausts the budget and
/// is still the rule's Deny; and the full budget gives that Deny.
#[test]
fn round2_finding9_deny_rule_decides_past_exhaustion() {
    let deny_cat = [Rule {
        id: RuleId("deny-cat".into()),
        scope: RuleScope::Global,
        tool_kind: ToolKind::Execute,
        tool_name: None,
        matcher: RuleMatcher::CommandPrefix {
            argv: vec!["cat".into()],
        },
        path_scope: None,
        decision: RuleDecision::Deny,
        origin: RuleOrigin::Settings,
        created_at_ms: 0,
    }];
    let line = format!("cat x;{}", " true;".repeat(200));
    let check = cmd_check(&line);
    let data = vec![Path::new("/h/u/.local/share/atrium").to_path_buf()];
    let prot_paths = vec![Path::new("/h/u/.config/atrium").to_path_buf()];
    let thread = ThreadId("t1".into());
    let protected = default_protected();
    let is_rule_deny = |v: &PolicyVerdict| matches!(v, PolicyVerdict::Deny { rule: Some(r), .. } if r.0 == "deny-cat");
    let mut exhausted_and_denied = 0;
    for preset in [Preset::Home, Preset::FullAccess] {
        let input = PolicyInput {
            check: &check,
            thread: &thread,
            provider: Provider::Claude,
            preset,
            cwd: Path::new("/h/u"),
            home: Path::new("/h/u"),
            atrium_data_paths: &data,
            atrium_protected_paths: &prot_paths,
            resolved_paths: &[],
            folder: None,
            git_dirs: &[],
            workspace_id: None,
        };
        let mut units = 0u64;
        while units < 400_000 {
            let mut b = ComputeBudget::new(units, limits::COMPUTE_BUDGET_ALLOC_BYTES);
            let ev = evaluate_call_with_budget(
                &input,
                &deny_cat,
                &protected,
                &VirtualTestResolver,
                &mut b,
            );
            assert!(
                !matches!(ev.verdict, PolicyVerdict::Allow { .. }),
                "{preset:?} at {units} units: {:?}",
                ev.verdict
            );
            let exhausted = ev
                .outcome
                .parts
                .iter()
                .any(|p| matches!(p.outcome, PartOutcome::Exhausted(_)));
            if exhausted && is_rule_deny(&ev.verdict) {
                exhausted_and_denied += 1;
            }
            units = if units < 64 { units + 1 } else { units * 2 };
        }
        let full = evaluate_call(&input, &deny_cat, &protected, &VirtualTestResolver);
        assert!(
            is_rule_deny(&full.verdict),
            "{preset:?}: {:?}",
            full.verdict
        );
    }
    assert!(
        exhausted_and_denied > 0,
        "no cutoff exhausted the budget after the Deny rule could match"
    );
}

/// Round 2, finding 3: a search selector whose last step is `..` names
/// directories. Reaching only home itself (or folders under the root) is no
/// hit: S8 exempts home (§5, §10 row 16) and an over-approximation never hits
/// (§1). A literal protected root reached that way still hits when the read
/// is recursive (S8), and the escape stays Unread (D-100).
#[test]
fn round2_finding3_parent_selectors_reaching_home_are_not_hits() {
    // round 3 (D-178): pointed at the restored `dev` search-filter matching
    let check_search_glob_best_effort =
        |roots: &[String],
         g: &str,
         recursive: bool,
         protected: &ProtectedSet,
         budget: &mut ComputeBudget,
         out: &mut Vec<PartResult>| {
            super::dev::check_search(
                roots,
                g,
                recursive,
                atrium_protocol::agent::ToolKind::Search,
                protected,
                budget,
                out,
            )
        };
    let mut protected = default_protected();
    protected.cwd = b"/h/u/proj".to_vec();
    let hits = |out: &[PartResult]| {
        out.iter()
            .any(|p| matches!(p.outcome, PartOutcome::HardDenyHit(_)))
    };
    for root in ["~/proj", "/h/u/proj"] {
        for recursive in [true, false] {
            for g in [
                "**/..",
                "~/proj/**/..",
                "**/a/b/../../..",
                "**/../.",
                "src/../..",
            ] {
                let mut budget = ComputeBudget::with_default_limits();
                let mut out = Vec::new();
                check_search_glob_best_effort(
                    &[root.to_string()],
                    g,
                    recursive,
                    &protected,
                    &mut budget,
                    &mut out,
                )
                .unwrap();
                assert!(!hits(&out), "{root} {g} recursive={recursive}: {out:?}");
            }
        }
    }
    // `~/.ssh/x/..` is `~/.ssh` itself: a recursive read of it is S8.
    let mut budget = ComputeBudget::with_default_limits();
    let mut out = Vec::new();
    check_search_glob_best_effort(
        &["/h/u/proj".to_string()],
        "~/.ssh/x/..",
        true,
        &protected,
        &mut budget,
        &mut out,
    )
    .unwrap();
    assert!(hits(&out), "{out:?}");
    // the files-selecting neighbour is still a hit
    let mut budget = ComputeBudget::with_default_limits();
    let mut out = Vec::new();
    check_search_glob_best_effort(
        &["/h/u/proj".to_string()],
        "**/../.ssh/id_rsa",
        false,
        &protected,
        &mut budget,
        &mut out,
    )
    .unwrap();
    assert!(hits(&out), "{out:?}");
}

fn rule(id: &str, scope: RuleScope, argv: &[&str], decision: RuleDecision) -> Rule {
    Rule {
        id: RuleId(id.into()),
        scope,
        tool_kind: ToolKind::Execute,
        tool_name: None,
        matcher: RuleMatcher::CommandPrefix {
            argv: argv.iter().map(|s| (*s).to_string()).collect(),
        },
        path_scope: None,
        decision,
        origin: RuleOrigin::Settings,
        created_at_ms: 0,
    }
}

fn any_rule_in(id: &str, scope: RuleScope) -> Rule {
    Rule {
        id: RuleId(id.into()),
        scope,
        tool_kind: ToolKind::Execute,
        tool_name: None,
        matcher: RuleMatcher::Any,
        path_scope: None,
        decision: RuleDecision::Allow,
        origin: RuleOrigin::Settings,
        created_at_ms: 0,
    }
}

fn exact_rule_in(id: &str, scope: RuleScope, argv: &[&str]) -> Rule {
    Rule {
        matcher: RuleMatcher::CommandExact {
            argv: argv.iter().map(|s| (*s).to_string()).collect(),
        },
        ..rule(id, scope, argv, RuleDecision::Allow)
    }
}

/// M1-57 round 5 (review round 4, finding 2; D-223, D-224, §1 step 3): an
/// unscoped Any rule covers no Unread part of a command line, so it
/// doesn't take the call from a lower-ranked rule: a Global Deny still
/// denies under a Thread Any, and a rule naming the program still allows
/// `python build.py` and `cargo test`, whatever the order or rank of the
/// Any rule.
#[test]
fn an_any_rule_covers_no_unread_part_of_a_command_line() {
    let t1 = || RuleScope::Thread {
        thread_id: ThreadId("t1".into()),
    };
    for (line, first) in [
        ("cat \"$X\"", "cat"),
        ("python -c 'print(1)'", "python"),
        ("for f in *; do cat \"$f\"; done", "cat"),
    ] {
        let rules = [
            any_rule_in("thread-any", t1()),
            rule(
                "global-deny",
                RuleScope::Global,
                &[first],
                RuleDecision::Deny,
            ),
        ];
        for preset in [Preset::Home, Preset::FullAccess] {
            let v = eval_cmd(line, &rules, preset).verdict;
            assert!(
                matches!(v, PolicyVerdict::Deny { .. }),
                "{line} {preset:?}: {v:?}"
            );
        }
    }
    for (line, argv, exact) in [
        ("python build.py", &["python", "build.py"][..], true),
        ("cargo test", &["cargo", "test"], false),
    ] {
        let named = |scope: RuleScope| {
            if exact {
                exact_rule_in("named", scope, argv)
            } else {
                rule("named", scope, argv, RuleDecision::Allow)
            }
        };
        let sets = [
            vec![
                any_rule_in("any", RuleScope::Global),
                named(RuleScope::Global),
            ],
            vec![
                named(RuleScope::Global),
                any_rule_in("any", RuleScope::Global),
            ],
            vec![any_rule_in("any", t1()), named(RuleScope::Global)],
            vec![named(RuleScope::Global), any_rule_in("any", t1())],
        ];
        for rules in &sets {
            for preset in [Preset::Home, Preset::FullAccess] {
                let v = eval_cmd(line, rules, preset).verdict;
                assert!(
                    matches!(v, PolicyVerdict::Allow { .. }),
                    "{line} {preset:?} {:?}: {v:?}",
                    rules.iter().map(|r| &r.id.0).collect::<Vec<_>>()
                );
            }
        }
        // the Any rule alone: a non-rememberable Ask (D-223)
        let ev = eval_cmd(line, &[any_rule_in("any", t1())], Preset::Home);
        assert_eq!(ev.verdict, PolicyVerdict::Ask, "{line}");
        assert!(ev.remember_matcher.is_none(), "{line}");
    }
}

/// Review 2, finding 8: a Deny found past exhaustion is never dropped, even
/// when the reserve run itself exhausts; and exhaustion creates no Deny (§1
/// step 3 before step 5, §8).
#[test]
fn round3_finding8_deny_kept_when_the_reserve_exhausts() {
    let folds = FoldRules::REV4;
    let line = "cat x";
    let mut b = ComputeBudget::with_default_limits();
    let parsed = crate::policy::v4::units::build_units(line, &folds, &mut b).unwrap();
    let effects: Vec<_> = parsed
        .units
        .iter()
        .map(|u| crate::policy::v4::tools::classify_unit(u, &folds, &mut b).unwrap())
        .collect();
    let check = cmd_check(line);
    let thread = ThreadId("t1".into());
    let ctx = crate::policy::model::RuleEvalContext {
        check: &check,
        thread_id: &thread,
        workspace_id: None,
        preset: Preset::FullAccess,
        units: &parsed.units,
        effects: &effects,
        targets: &[],
        outcomes: &[],
        best_effort: &parsed.best_effort,
        folds: &folds,
    };
    let rules = [
        rule("allow-ls", RuleScope::Global, &["ls"], RuleDecision::Allow),
        rule("deny-cat", RuleScope::Global, &["cat"], RuleDecision::Deny),
    ];
    // the reserve is spent at once: the Deny comes from the per-rule run
    let mut reserve = ComputeBudget::new(0, 0);
    let mut second = ComputeBudget::with_default_limits();
    let d = super::deny_past_exhaustion(&ctx, &rules, &mut reserve, &mut second);
    assert_eq!(d.map(|(_, id)| id.0), Some("deny-cat".to_string()));
    // with the reserve intact, the full run decides
    let mut reserve = ComputeBudget::with_default_limits();
    let mut second = ComputeBudget::new(0, 0);
    let d = super::deny_past_exhaustion(&ctx, &rules, &mut reserve, &mut second);
    assert_eq!(d.map(|(_, id)| id.0), Some("deny-cat".to_string()));
    // both spent: no Deny is created
    let mut reserve = ComputeBudget::new(0, 0);
    let mut second = ComputeBudget::new(0, 0);
    assert!(super::deny_past_exhaustion(&ctx, &rules, &mut reserve, &mut second).is_none());

    // Review 3, finding 7: with mixed scopes the per-rule run keeps `dev`'s
    // precedence (thread over Home over global, §1 step 3), whatever the
    // storage order; another thread's rule doesn't apply.
    let mixed = [
        rule(
            "global-deny",
            RuleScope::Global,
            &["cat"],
            RuleDecision::Deny,
        ),
        rule(
            "other-thread-deny",
            RuleScope::Thread {
                thread_id: ThreadId("t2".into()),
            },
            &["cat"],
            RuleDecision::Deny,
        ),
        rule("home-deny", RuleScope::Home, &["cat"], RuleDecision::Deny),
        rule(
            "thread-deny",
            RuleScope::Thread {
                thread_id: ThreadId("t1".into()),
            },
            &["cat"],
            RuleDecision::Deny,
        ),
    ];
    let mut reserve = ComputeBudget::new(0, 0);
    let mut second = ComputeBudget::with_default_limits();
    let d = super::deny_past_exhaustion(&ctx, &mixed, &mut reserve, &mut second);
    assert_eq!(d.map(|(_, id)| id.0), Some("thread-deny".to_string()));
    let mut reserve = ComputeBudget::new(0, 0);
    let mut second = ComputeBudget::with_default_limits();
    // the context is FullAccess, where a Home-scope rule doesn't apply (P3's
    // `scope_rank`), so the global rule decides
    let d = super::deny_past_exhaustion(&ctx, &mixed[..3], &mut reserve, &mut second);
    assert_eq!(d.map(|(_, id)| id.0), Some("global-deny".to_string()));
}

// M1-52 round 1, finding 8: the structural byte cap on a file tool's paths
// and on a command's directory, through `evaluate_call` and
// `evaluate_call_with_budget` directly (§1 step 1, §8, D-150).

fn m1_52_paths_check(paths: Vec<String>) -> ToolCheck {
    ToolCheck {
        call_id: None,
        kind: ToolKind::Read,
        name: "Read".into(),
        title: None,
        input: json!({ "paths": paths }),
        subject: ToolSubject::Paths {
            paths,
            glob: None,
            recursive: false,
        },
        turn: 1,
    }
}

fn m1_52_cmd_check_in(line: &str, cwd: &str) -> ToolCheck {
    ToolCheck {
        call_id: None,
        kind: ToolKind::Execute,
        name: "Bash".into(),
        title: None,
        input: json!({ "command": line, "cwd": cwd }),
        subject: ToolSubject::Command {
            line: line.into(),
            cwd: Some(cwd.into()),
        },
        turn: 1,
    }
}

/// Evaluates `check` under FullAccess, with the default budget or with a
/// zero one (D-150: the cap is checked before any charge).
fn m1_52_eval(check: &ToolCheck, zero_budget: bool) -> crate::policy::model::CallEvaluation {
    let data = vec![Path::new("/h/u/.local/share/atrium").to_path_buf()];
    let prot_paths = vec![Path::new("/h/u/.config/atrium").to_path_buf()];
    let thread = ThreadId("t1".into());
    let input = PolicyInput {
        check,
        thread: &thread,
        provider: Provider::Claude,
        preset: Preset::FullAccess,
        cwd: Path::new("/h/u"),
        home: Path::new("/h/u"),
        atrium_data_paths: &data,
        atrium_protected_paths: &prot_paths,
        resolved_paths: &[],
        folder: None,
        git_dirs: &[],
        workspace_id: None,
    };
    let protected = default_protected();
    if zero_budget {
        let mut budget = ComputeBudget::new(0, 0);
        evaluate_call_with_budget(&input, &[], &protected, &VirtualTestResolver, &mut budget)
    } else {
        evaluate_call(&input, &[], &protected, &VirtualTestResolver)
    }
}

fn m1_52_is_too_large(ev: &crate::policy::model::CallEvaluation) -> bool {
    let denied = matches!(
        &ev.verdict,
        PolicyVerdict::Deny { reason, rule: None } if reason == "too large to check"
    );
    let part = ev
        .outcome
        .parts
        .iter()
        .any(|p| matches!(p.outcome, PartOutcome::TooLarge(Cap::Bytes)));
    denied && part
}

fn m1_52_has_too_large_part(ev: &crate::policy::model::CallEvaluation) -> bool {
    ev.outcome
        .parts
        .iter()
        .any(|p| matches!(p.outcome, PartOutcome::TooLarge(_)))
}

#[test]
fn m1_52_r1_paths_over_max_bytes_in_total_are_too_large() {
    // 20 paths of 25 KiB: each under the cap, 500 KiB together
    let paths: Vec<String> = (0..20)
        .map(|i| format!("{i:02}{}", "a".repeat(25 * 1024 - 2)))
        .collect();
    let check = m1_52_paths_check(paths);
    assert!(m1_52_is_too_large(&m1_52_eval(&check, false)));
    assert!(m1_52_is_too_large(&m1_52_eval(&check, true)));
}

#[test]
fn m1_52_r1_paths_of_exactly_max_bytes_are_not_too_large() {
    // four paths of a quarter of the cap each: exactly `MAX_BYTES`
    let quarter = limits::MAX_BYTES / 4;
    let paths: Vec<String> = (0..4)
        .map(|i| format!("{i}{}", "b".repeat(quarter - 1)))
        .collect();
    assert_eq!(
        paths.iter().map(String::len).sum::<usize>(),
        limits::MAX_BYTES
    );
    let ev = m1_52_eval(&m1_52_paths_check(paths), false);
    assert!(!m1_52_has_too_large_part(&ev));
    assert!(!matches!(
        &ev.verdict,
        PolicyVerdict::Deny { reason, .. } if reason == "too large to check"
    ));
}

#[test]
fn m1_52_r1_command_cwd_over_max_bytes_is_too_large() {
    let cwd = format!("/{}", "c".repeat(limits::MAX_BYTES));
    assert_eq!(cwd.len(), limits::MAX_BYTES + 1);
    let check = m1_52_cmd_check_in("ls", &cwd);
    assert!(m1_52_is_too_large(&m1_52_eval(&check, false)));
    assert!(m1_52_is_too_large(&m1_52_eval(&check, true)));
}

#[test]
fn m1_52_r1_command_cwd_of_exactly_max_bytes_is_not_too_large() {
    let cwd = format!("/{}", "c".repeat(limits::MAX_BYTES - 1));
    assert_eq!(cwd.len(), limits::MAX_BYTES);
    let ev = m1_52_eval(&m1_52_cmd_check_in("ls", &cwd), false);
    assert!(!m1_52_has_too_large_part(&ev));
    assert!(!matches!(
        &ev.verdict,
        PolicyVerdict::Deny { reason, .. } if reason == "too large to check"
    ));
}

#[test]
fn m1_52_r11_by_word_set_is_linear_in_its_paths() {
    // Round 11, finding 5 (§8): N distinct long canonical paths of one
    // spelling go into the call's `by_word` set at a charged cost linear in
    // N (each insert hashes its key and path once), not N × the paths
    // already there. Inserting each again is a charged lookup, with no new
    // allocation. The cost of 2N paths is at most about twice that of N, in
    // units and in allocation.
    let prefix = format!("/h/u/proj/{}", "a/".repeat(200));
    let cost = |n: usize| {
        let mut by_word: std::collections::HashMap<
            String,
            std::collections::HashSet<std::path::PathBuf>,
        > = std::collections::HashMap::new();
        let mut m = ComputeBudget::new(u64::MAX / 4, usize::MAX / 4);
        let (units, alloc) = (m.remaining_units(), m.remaining_alloc_bytes());
        for k in 0..n {
            let p = std::path::PathBuf::from(format!("{prefix}x{k:06}"));
            super::by_word_insert(&mut by_word, "x", &p, &mut m).unwrap();
            let before = m.remaining_alloc_bytes();
            super::by_word_insert(&mut by_word, "x", &p, &mut m).unwrap();
            assert_eq!(m.remaining_alloc_bytes(), before, "a repeat allocates");
        }
        assert_eq!(by_word.get("x").map_or(0, |s| s.len()), n);
        (
            units - m.remaining_units(),
            alloc - m.remaining_alloc_bytes(),
        )
    };
    let (n_units, n_alloc) = cost(200);
    let (two_n_units, two_n_alloc) = cost(400);
    assert!(n_units > 0 && n_alloc > 0);
    assert!(
        two_n_units * 10 <= n_units * 22,
        "units: {n_units} for 200, {two_n_units} for 400"
    );
    assert!(
        two_n_alloc * 10 <= n_alloc * 22,
        "alloc: {n_alloc} for 200, {two_n_alloc} for 400"
    );
}

/// M1-67 (issue 29): wherever the budget runs out, a hard deny the call
/// holds is found on the reserve, and one it doesn't hold never appears. Each
/// call runs with its budget cut short at some 300 places, from nothing left
/// to all it needs, in compute and in storage: before the line is read (by
/// discovery, say), inside P1 and P2, halfway through the facts P2 lends the
/// best-effort pass, in an unknown tool's lexer. The directory a call names
/// is read the same at every place. Real files: `f` leaves the project, and
/// `sub/f` doesn't.
#[cfg(unix)]
#[test]
fn hard_denies_are_matched_on_the_reserve_wherever_the_budget_ends() {
    use crate::policy::v4::paths::FsResolver;

    let dir = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
    let proj = home.join("proj");
    for d in ["proj/sub", ".ssh", "outside"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    std::fs::write(home.join(".ssh/id_rsa"), "PRIVATE KEY").unwrap();
    std::fs::write(proj.join("sub/f"), "").unwrap();
    std::os::unix::fs::symlink(home.join("outside"), proj.join("f")).unwrap();
    let bytes = |p: &Path| p.as_os_str().as_encoded_bytes().to_vec();
    let protected = ProtectedSet {
        home: bytes(&home),
        cwd: bytes(&proj),
        ..default_protected()
    };
    let eval = |subject: &ToolSubject, value: &serde_json::Value, budget: &mut ComputeBudget| {
        let check = ToolCheck {
            input: value.clone(),
            subject: subject.clone(),
            ..cmd_check("")
        };
        let thread = ThreadId("t1".into());
        let input = PolicyInput {
            check: &check,
            thread: &thread,
            provider: Provider::Claude,
            preset: Preset::FullAccess,
            cwd: &proj,
            home: &home,
            atrium_data_paths: &[],
            atrium_protected_paths: &[],
            resolved_paths: &[],
            folder: None,
            git_dirs: &[],
            workspace_id: None,
        };
        evaluate_call_with_budget(&input, &[], &protected, &FsResolver::new(), budget).verdict
    };
    // a call's budget, all but `units` and `alloc` of it spent
    let left = |units: u64, alloc: usize| {
        let mut b = ComputeBudget::with_default_limits();
        b.reserve_for_deny();
        let (u, a) = (b.remaining_units(), b.remaining_alloc_bytes());
        b.charge(u - units.min(u)).unwrap();
        b.charge_alloc(a - alloc.min(a)).unwrap();
        b
    };

    let command = |line: &str, cwd: Option<&str>| {
        let subject = ToolSubject::Command {
            line: line.into(),
            cwd: cwd.map(Into::into),
        };
        (subject, json!({}))
    };
    let unknown = |value| (ToolSubject::Unknown, value);
    let sub = bytes(&proj.join("sub"));
    let sub = std::str::from_utf8(&sub).unwrap();
    let mut wrong = vec![];
    for ((subject, value), hard) in [
        (command("sudo id", None), true),
        (command("rm -rf ../x", None), true),
        (command("rm -rf ../x", Some("sub")), false),
        (command("rm -rf ../../x", Some("sub")), true),
        (command("rm -rf x", Some(sub)), false),
        (command("rm -rf x", Some("/opt")), true),
        (command("rm -rf x", Some("~")), true),
        (command("rm -rf x", Some("$HOME")), true),
        (command("cat id_rsa", Some("~/.ssh")), true),
        (command("rm -rf ../x", Some("$PWD/sub")), false),
        (command("rm -rf ../../x", Some("${PWD}/sub")), true),
        (command("echo sudo id", None), false),
        // `f` in `sub` is not the `f` that leaves the project (review
        // round 1, finding 1)
        (command("cat f; cd sub && rm -rf f", None), false),
        (command("cat f; sh -c 'cd sub && rm -rf f'", None), false),
        (unknown(json!({ "script": "sudo id" })), true),
        (unknown(json!(["echo a b c", "ls", "rm -rf /"])), true),
        (unknown(json!({ "script": "rm -rf sub/x" })), false),
    ] {
        let mut full = left(u64::MAX, usize::MAX);
        let (u, a) = (full.remaining_units(), full.remaining_alloc_bytes());
        let _ = eval(&subject, &value, &mut full);
        let (u, a) = (u - full.remaining_units(), a - full.remaining_alloc_bytes());
        assert!(!full.is_exhausted());
        let places = 300;
        let cuts = (0..=places).flat_map(|k| {
            [
                (u * k / places, usize::MAX),
                (u64::MAX, a * k as usize / places as usize),
            ]
        });
        for (units, alloc) in cuts {
            let v = eval(&subject, &value, &mut left(units, alloc));
            if matches!(v, PolicyVerdict::HardDeny { .. }) != hard {
                wrong.push(format!(
                    "{subject:?} {value} of {u}/{a}, left {units}/{alloc}: {v:?}"
                ));
                break;
            }
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));

    // a budget without a reserve finds none
    let (subject, value) = command("sudo id", None);
    let v = eval(&subject, &value, &mut ComputeBudget::new(8, 8));
    assert!(matches!(v, PolicyVerdict::Ask), "{v:?}");
}

/// M1-67: a string of an unknown tool that costs too much keeps the hard
/// denies beside it, and without one it asks.
#[test]
fn an_unknown_tools_long_words_keep_its_hard_denies() {
    let words = vec![format!("-e{}", "/a".repeat(2040)); 20].join(" ");
    for (tail, hard) in [("sudo id", true), ("true", false)] {
        let check = ToolCheck {
            input: json!({ "script": format!("echo {words}; {tail}") }),
            subject: ToolSubject::Unknown,
            ..cmd_check("")
        };
        let thread = ThreadId("t1".into());
        let input = PolicyInput {
            check: &check,
            thread: &thread,
            provider: Provider::Claude,
            preset: Preset::FullAccess,
            cwd: Path::new("/h/u"),
            home: Path::new("/h/u"),
            atrium_data_paths: &[],
            atrium_protected_paths: &[],
            resolved_paths: &[],
            folder: None,
            git_dirs: &[],
            workspace_id: None,
        };
        let mut b = ComputeBudget::with_default_limits();
        let protected = default_protected();
        let v = evaluate_call_with_budget(&input, &[], &protected, &VirtualTestResolver, &mut b);
        assert!(b.is_exhausted());
        assert_eq!(
            matches!(v.verdict, PolicyVerdict::HardDeny { .. }),
            hard,
            "{tail:?}: {:?}",
            v.verdict
        );
    }
}
